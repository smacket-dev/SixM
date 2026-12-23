//! SixM v0.5: in-world pages on Windows (FiveM's DUI): a WebView2 page with no window, its picture copied to
//! memory for the overlay. Part of the browser thread (win.rs); everything here runs on it.
//!
//! - The page draws into a `Windows.UI.Composition` visual that is attached to no window
//!   (`ICoreWebView2CompositionController`), so nothing of it ever shows on the desktop, and mouse input goes to
//!   it directly (`SendMouseInput`), without moving the player's cursor.
//! - `Windows.Graphics.Capture` captures that visual (never the screen or a window) into textures on a Direct3D
//!   11 device of our own; the game's device is never touched. The capture only gives a picture when the page
//!   changed, so a still page costs nothing.
//! - [`capture`] runs on a timer while such pages are open: it hides pages nobody looks at (their rendering
//!   stops) and copies new pictures within the budget of [`Surfaces`](sixm_lua_client::sixm_nui::surface).

use std::sync::{mpsc, Arc};

use sixm_lua_client::sixm_nui::route;
use sixm_lua_client::sixm_nui::surface::Frame;
use sixm_lua_client::sixm_nui::{Button, Event, Mouse, ViewId};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, Result, PCWSTR};
use windows_numerics::Vector2;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::UI::Composition::{Compositor, ContainerVisual};
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, DXGI_ERROR_DEVICE_REMOVED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::super::surfaces;
use super::{send, set_up, to_win, Shared, View, CAPTURE_MS, CAPTURE_TIMER, VIEW_CLASS};

/// What all in-world pages share.
#[derive(Clone)]
pub(super) struct Graphics {
    compositor: Compositor,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
}

/// Tests set this to act as if the graphics driver restarted, once.
#[cfg(test)]
pub(in super::super) static LOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// One in-world page's rendering and capture.
pub(super) struct Offscreen {
    size: (u32, u32),
    composition: ICoreWebView2CompositionController,
    _root: ContainerVisual,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// The device `pool` and `staging` belong to.
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    /// A new picture that waits for its turn in the budget.
    held: Option<Direct3D11CaptureFrame>,
    visible: bool,
    /// Mouse: where it is and which buttons are down.
    at: POINT,
    buttons: i32,
}

impl Drop for Offscreen {
    fn drop(&mut self) {
        if let Some(f) = self.held.take() {
            let _ = f.Close();
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// The dispatcher queue a compositor needs on this thread. It is kept as soon as it is made, whatever fails
/// after it, so a page that tries again doesn't make a second one.
fn queue(st: &Shared) -> Result<()> {
    if st.borrow().queue.is_some() {
        return Ok(());
    }
    // SAFETY: a dispatcher queue for this thread, which runs a message loop (win.rs `run`) and has none yet:
    // the one ever made here is kept in the state until the thread ends.
    let made = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE })?
    };
    st.borrow_mut().queue = Some(made);
    Ok(())
}

fn graphics() -> Result<Graphics> {
    let compositor = Compositor::new()?;
    let (device, context, winrt) = any_device()?;
    Ok(Graphics { compositor, device, context, winrt })
}

fn any_device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    let (device, context) = device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| device(D3D_DRIVER_TYPE_WARP))?;
    // SAFETY: wraps our own live device for the capture API.
    let winrt = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)? }.cast()?;
    Ok((device, context, winrt))
}

impl Graphics {
    /// The graphics driver restarted (or the card went away): nothing on this device works any more.
    fn lost(&self) -> bool {
        #[cfg(test)]
        if LOSE.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        // SAFETY: a query on our own device.
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }

    /// A new device for pages opened from now on. (The queue and compositor stay: one per thread.)
    fn renew(&mut self) -> Result<()> {
        (self.device, self.context, self.winrt) = any_device()?;
        Ok(())
    }
}

fn device(kind: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: Direct3D's documented entry point; it only writes our two out-parameters.
    unsafe { D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))? };
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(windows::Win32::Foundation::E_FAIL.into()),
    }
}

/// Opens an in-world page.
pub(super) fn open(st: &Shared, view: ViewId, url: &str, init_script: &str, size: (u32, u32)) {
    let Some(id) = view.surface.filter(|_| !st.borrow().views.contains_key(&view)) else { return };
    let (env, devtools, wake) = {
        let s = st.borrow();
        (s.env.clone(), s.devtools, s.wake)
    };
    let Some(env) = env else { return send(st, Event::Failed { view, why: "the browser isn't running".into() }) };
    let g = st.borrow().graphics.clone();
    let g = match g {
        Some(mut g) if g.lost() => g.renew().map(|()| g),
        Some(g) => Ok(g),
        None => queue(st).and_then(|()| graphics()),
    };
    let g = match g {
        Ok(g) => g,
        Err(e) => return send(st, Event::Failed { view, why: format!("in-world pages can't be drawn on this PC: {e}") }),
    };
    st.borrow_mut().graphics = Some(g.clone());
    match make(&g, &env, &view, url, init_script, size, devtools) {
        Ok(v) => {
            surfaces(|s, now| s.open(id, now));
            st.borrow_mut().views.insert(view, v);
            // SAFETY: a timer on our own message window; setting it again only restarts it.
            unsafe { SetTimer(Some(wake), CAPTURE_TIMER, CAPTURE_MS, None) };
        }
        Err(e) => send(st, Event::Failed { view, why: format!("couldn't open the page: {e}") }),
    }
}

fn make(g: &Graphics, env: &ICoreWebView2Environment, view: &ViewId, url: &str, init_script: &str, size: (u32, u32), devtools: bool) -> Result<View> {
    let env: ICoreWebView2Environment3 = env.cast()?;
    // SAFETY: a message-only window of our own class: it is never shown and only names the page's parent.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(WINDOW_EX_STYLE::default(), VIEW_CLASS, PCWSTR::null(), WINDOW_STYLE::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance.into()), None)?
    };
    // A web address leaves nothing behind for the next server: no cookies, storage or cache.
    let private = !route::origin(&view.resource).is_some_and(|o| url.starts_with(&o));
    let made = controller(&env, hwnd, private).and_then(|composition| {
        let controller: ICoreWebView2Controller = composition.cast()?;
        let made = attach(g, composition, &controller, size).and_then(|o| Ok((set_up(&controller, view, url, init_script, devtools), o)));
        match made {
            Ok((Ok(webview), o)) => Ok(View { hwnd, controller, webview, interactive: false, offscreen: Some(o) }),
            Ok((Err(e), o)) => {
                drop(o);
                // SAFETY: closing the controller we just made, once.
                let _ = unsafe { controller.Close() };
                Err(e)
            }
            Err(e) => {
                // SAFETY: as above.
                let _ = unsafe { controller.Close() };
                Err(e)
            }
        }
    });
    if made.is_err() {
        // SAFETY: our own window.
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    made
}

fn controller(env: &ICoreWebView2Environment3, hwnd: HWND, private: bool) -> Result<ICoreWebView2CompositionController> {
    let (tx, rx) = mpsc::channel();
    let env: ICoreWebView2Environment10 = env.cast()?;
    // SAFETY: options of our own, set before they are used.
    let options = unsafe {
        let o = env.CreateCoreWebView2ControllerOptions()?;
        o.SetIsInPrivateModeEnabled(private)?;
        o
    };
    CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
        // SAFETY: WebView2's documented call, with our own window as the parent.
        Box::new(move |handler| unsafe { env.CreateCoreWebView2CompositionControllerWithOptions(hwnd, &options, &handler) }.map_err(webview2_com::Error::WindowsError)),
        Box::new(move |hr, c| {
            hr?;
            let _ = tx.send(c);
            Ok(())
        }),
    )
    .map_err(to_win)?;
    rx.recv().ok().flatten().ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
}

/// Points the page at a visual of its size and starts capturing that.
fn attach(g: &Graphics, composition: ICoreWebView2CompositionController, controller: &ICoreWebView2Controller, size: (u32, u32)) -> Result<Offscreen> {
    let (w, h) = (size.0 as i32, size.1 as i32);
    let extent = Vector2 { X: w as f32, Y: h as f32 };
    let root = g.compositor.CreateContainerVisual()?;
    root.SetSize(extent)?;
    root.SetIsVisible(true)?;
    let page = g.compositor.CreateContainerVisual()?;
    page.SetSize(extent)?;
    root.Children()?.InsertAtTop(&page)?;
    // SAFETY: calls on the controller we were just given, on its thread. WebView2 keeps its own reference to the
    // visual.
    unsafe {
        composition.SetRootVisualTarget(&page)?;
        if let Ok(c) = controller.cast::<ICoreWebView2Controller2>() {
            c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 })?;
        }
        // The page's pixels are the script's, whatever the desktop's scale.
        if let Ok(c) = controller.cast::<ICoreWebView2Controller3>() {
            c.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
            c.SetShouldDetectMonitorScaleChanges(false)?;
            c.SetRasterizationScale(1.0)?;
        }
        controller.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h })?;
        controller.SetIsVisible(true)?;
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
    };
    let mut staging = None;
    // SAFETY: a texture on our own device; only writes our out-parameter.
    unsafe { g.device.CreateTexture2D(&desc, None, Some(&mut staging))? };
    let staging = staging.ok_or(windows::Win32::Foundation::E_POINTER)?;
    let item = GraphicsCaptureItem::CreateFromVisual(&root)?;
    // Three buffers: one may wait for its turn while the page draws the next.
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&g.winrt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, SizeInt32 { Width: w, Height: h })?;
    let session = pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsCursorCaptureEnabled(false);
    let o = Offscreen { size, composition, _root: root, pool, session, context: g.context.clone(), staging, held: None, visible: true, at: POINT::default(), buttons: 0 };
    o.session.StartCapture()?;
    Ok(o)
}

/// Every [`CAPTURE_MS`] while in-world pages are open.
pub(super) fn capture() {
    let Some(st) = super::shared() else { return };
    let mut failed = Vec::new();
    let mut lost = Vec::new();
    let mut shown = Vec::new();
    {
        let Ok(mut s) = st.try_borrow_mut() else { return };
        let s = &mut *s;
        let mut ready = Vec::new();
        let mut any = false;
        for (id, v) in &mut s.views {
            let (Some(o), Some(n)) = (&mut v.offscreen, id.surface) else { continue };
            any = true;
            let visible = surfaces(|s, now| s.visible(n, now));
            if visible != o.visible {
                shown.push((v.controller.clone(), visible));
                o.visible = visible;
            }
            while let Ok(f) = o.pool.TryGetNextFrame() {
                if let Some(old) = o.held.replace(f) {
                    let _ = old.Close();
                }
            }
            if o.held.is_some() {
                ready.push((n, u64::from(o.size.0) * u64::from(o.size.1)));
            }
        }
        if !any {
            // SAFETY: our own timer on our own window.
            let _ = unsafe { KillTimer(Some(s.wake), CAPTURE_TIMER) };
            return;
        }
        for n in surfaces(|s, now| s.pick(&ready, now)) {
            let Some((id, v)) = s.views.iter_mut().find(|(id, _)| id.surface == Some(n)) else { continue };
            let Some(o) = &mut v.offscreen else { continue };
            let Some(f) = o.held.take() else { continue };
            let copied = copy(o, &f);
            let _ = f.Close();
            match copied {
                Ok(Some(frame)) => surfaces(|s, _| s.publish(n, Arc::new(frame))),
                Ok(None) => {}
                Err(e) => failed.push((id.clone(), e)),
            }
        }
        // Pictures just stop when the driver restarts: every page of the old device is over.
        if let Some(why) = s.graphics.as_ref().filter(|g| g.lost()).map(|_| windows::core::Error::from(DXGI_ERROR_DEVICE_REMOVED)) {
            lost = s.views.iter().filter(|(_, v)| v.offscreen.is_some()).map(|(id, _)| (id.clone(), why.clone())).collect();
            failed.clear();
            // If there's no new device yet, `open` tries again.
            let _ = s.graphics.as_mut().map(Graphics::renew);
        }
    }
    for (controller, visible) in shown {
        // SAFETY: a live controller of this thread; no borrow is held, as the page may call back. A hidden page
        // stops drawing (its scripts run on).
        let _ = unsafe { controller.SetIsVisible(visible) };
    }
    for (view, e) in failed {
        send(&st, Event::Failed { view, why: format!("its picture can't be read: {e}") });
    }
    for (view, e) in lost {
        send(&st, Event::Lost { view, why: format!("the graphics driver restarted ({e})") });
    }
}

/// Copies a captured picture to memory. `None` if it isn't the page's size (yet).
fn copy(o: &Offscreen, f: &Direct3D11CaptureFrame) -> Result<Option<Frame>> {
    let (w, h) = o.size;
    let access: IDirect3DDxgiInterfaceAccess = f.Surface()?.cast()?;
    // SAFETY: the texture behind a live frame, on the page's own device.
    let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: fills our own struct.
    unsafe { texture.GetDesc(&mut desc) };
    if desc.Width < w || desc.Height < h {
        return Ok(None);
    }
    let part = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
    let mut px = Vec::with_capacity(w as usize * h as usize);
    // SAFETY: both textures are BGRA on the page's device and `part` fits both. While mapped, `pData` has `h` rows of
    // `RowPitch` bytes, each at least `w` 4-byte pixels and 4-byte aligned; they are copied out before Unmap.
    unsafe {
        o.context.CopySubresourceRegion(&o.staging, 0, 0, 0, 0, &texture, 0, Some(&part));
        o.context.Map(&o.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        for y in 0..h as usize {
            let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize).cast::<u32>();
            px.extend_from_slice(std::slice::from_raw_parts(row, w as usize));
        }
        o.context.Unmap(&o.staging, 0);
    }
    Ok(Frame::new(w, h, px))
}

/// Mouse input from a script, as if the cursor were over the page.
pub(super) fn mouse(st: &Shared, view: &ViewId, input: Mouse) {
    if let Mouse::Wheel { dx, dy } = input {
        if dx != 0 && dy != 0 {
            mouse(st, view, Mouse::Wheel { dx: 0, dy });
            return mouse(st, view, Mouse::Wheel { dx, dy: 0 });
        }
    }
    let (composition, kind, buttons, data, at) = {
        let mut s = st.borrow_mut();
        let Some(o) = s.views.get_mut(view).and_then(|v| v.offscreen.as_mut()) else { return };
        let mut data = 0;
        let kind = match input {
            Mouse::Move { x, y } => {
                o.at = POINT { x, y };
                COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE
            }
            Mouse::Down(b) => {
                let (down, _, key) = button(b);
                o.buttons |= key.0;
                down
            }
            Mouse::Up(b) => {
                let (_, up, key) = button(b);
                o.buttons &= !key.0;
                up
            }
            Mouse::Wheel { dx: 0, dy } => {
                data = dy;
                COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL
            }
            Mouse::Wheel { dx, .. } => {
                data = dx;
                COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL
            }
        };
        (o.composition.clone(), kind, o.buttons, data, o.at)
    };
    // SAFETY: a live controller of this thread; the borrow above is over, as the page may call back.
    let _ = unsafe { composition.SendMouseInput(kind, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(buttons), data as u32, at) };
}

fn button(b: Button) -> (COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS) {
    match b {
        Button::Left => (COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON),
        Button::Middle => (COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_MIDDLE_BUTTON),
        Button::Right => (COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON),
    }
}
