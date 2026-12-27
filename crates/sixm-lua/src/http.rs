//! SixM v0.4: server scripts' HTTP. `PerformHttpRequest` (outgoing, through [`sixm_http::Client`]) and
//! `SetHttpHandler` (incoming, from the server's local-only listener). The Lua and JavaScript sides
//! are in `server.lua` and `sixm-js`'s prelude; both talk to the natives here, under `SixM.Http*`.
//!
//! Results come back as the runtime's own events, delivered to the one resource concerned
//! (`Engine::trigger_event_in`), which scripts can neither trigger nor fake:
//! - `__sixm_internal:httpResponse(id, status, body, headers, error)`
//! - `__sixm_internal:httpRequest(id, method, path, headers, body, address)`

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Weak;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sixm_http::{Client, HostPattern, Incoming, Policy, Reply, Request, Response, HANDLER_TIMEOUT, MAX_REPLY_BODY};
use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, Engine, ResHandle, ScriptValue};

use crate::ServerSide;

pub const RESPONSE_EVENT: &str = "__sixm_internal:httpResponse";
pub const REQUEST_EVENT: &str = "__sixm_internal:httpRequest";

/// Convars the operator sets (in server.cfg) to shape what scripts may reach.
pub const CONVAR_ALLOWED: &str = "sixm_httpAllowedHosts";
pub const CONVAR_PRIVATE: &str = "sixm_httpAllowPrivate";
pub const CONVAR_CONCURRENT: &str = "sixm_httpMaxConcurrent";
pub const CONVAR_RESPONSE: &str = "sixm_httpMaxResponseBytes";

struct Pending {
    resource: String,
    reply: mpsc::Sender<Reply>,
    until: Instant,
}

/// The runtime's HTTP state.
pub(crate) struct Http {
    client: Client,
    /// Resources with a `SetHttpHandler` handler.
    handlers: BTreeSet<String>,
    /// Requests handed to a handler that hasn't answered yet.
    pending: BTreeMap<u64, Pending>,
    next_in: u64,
    /// Requests whose text stands for bytes, one character each: Node.js's `http` for JavaScript, whose strings are
    /// no bytes. Their answers come the same way, whatever the status.
    raw: BTreeMap<u64, String>,
}

impl Default for Http {
    fn default() -> Self {
        Self { client: Client::default(), handlers: BTreeSet::new(), pending: BTreeMap::new(), next_in: 0, raw: BTreeMap::new() }
    }
}

fn truthy(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "on" | "yes")
}

impl Http {
    /// A convar changed. Returns a line for the log when the value was not understood.
    pub fn convar(&mut self, name: &str, value: &str) -> Option<String> {
        let mut p = self.client.policy().clone();
        let mut warn = None;
        if name.eq_ignore_ascii_case(CONVAR_ALLOWED) {
            let (ok, bad) = Policy::parse_allowed(value);
            if !bad.is_empty() {
                warn = Some(format!("{CONVAR_ALLOWED}: ignored {} (use host names, *.domain or *)", bad.join(", ")));
            }
            p.allowed = ok;
        } else if name.eq_ignore_ascii_case(CONVAR_PRIVATE) {
            p.allow_private = truthy(value);
        } else if name.eq_ignore_ascii_case(CONVAR_CONCURRENT) {
            match value.trim().parse::<usize>() {
                Ok(n @ 1..=256) => p.max_concurrent = n,
                _ => warn = Some(format!("{CONVAR_CONCURRENT}: {value:?} is not a number from 1 to 256")),
            }
        } else if name.eq_ignore_ascii_case(CONVAR_RESPONSE) {
            match value.trim().parse::<usize>() {
                Ok(n @ 1..=67_108_864) => p.max_response = n,
                _ => warn = Some(format!("{CONVAR_RESPONSE}: {value:?} is not a number of bytes from 1 to 67108864")),
            }
        } else {
            return None;
        }
        self.client.set_policy(p);
        warn
    }

    pub fn policy(&self) -> &Policy {
        self.client.policy()
    }

    pub fn set_policy(&mut self, p: Policy) {
        self.client.set_policy(p);
    }

    /// The resource stopped: its requests are forgotten, its handler goes and requests waiting on it
    /// are answered 503.
    pub fn stop(&mut self, resource: &str) {
        self.client.forget(resource);
        self.handlers.remove(resource);
        self.raw.retain(|_, owner| owner != resource);
        let ids: Vec<u64> = self.pending.iter().filter(|(_, p)| p.resource == resource).map(|(id, _)| *id).collect();
        for id in ids {
            if let Some(p) = self.pending.remove(&id) {
                let _ = p.reply.send(Reply::text(503, &format!("resource {resource} stopped")));
            }
        }
    }

    pub fn has_handler(&self, resource: &str) -> bool {
        self.handlers.contains(resource)
    }

    /// Requests waiting for a handler's answer.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

/// Headers from a script table `{ ['Name'] = 'value' }`, in name order.
fn headers_from(t: Option<Table>) -> mlua::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    if let Some(t) = t {
        for pair in t.pairs::<Value, Value>() {
            let (k, v) = pair?;
            let s = |v: &Value| match v {
                Value::String(s) => Ok(s.to_str()?.to_string()),
                Value::Integer(i) => Ok(i.to_string()),
                Value::Number(n) => Ok(n.to_string()),
                Value::Boolean(b) => Ok(b.to_string()),
                other => Err(lua_err(format!("header values are strings or numbers, not a {}", other.type_name()))),
            };
            out.push((s(&k)?, s(&v)?));
            if out.len() > sixm_http::MAX_HEADERS {
                return Err(lua_err(format!("at most {} headers", sixm_http::MAX_HEADERS)));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The natives behind `PerformHttpRequest` and `SetHttpHandler` (in table `SixM` for both languages).
pub(crate) fn install(n: &Table, lua: &Lua, side: Weak<ServerSide>, res: &ResHandle) -> mlua::Result<()> {
    let ctx = {
        let res = res.clone();
        move || -> mlua::Result<(std::rc::Rc<ServerSide>, ResHandle)> {
            res.check()?;
            Ok((side.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?, res.clone()))
        }
    };

    // http_request{ url=, method=, data=, headers=, followLocation=, timeout=, raw= } -> id. Every id gets
    // exactly one RESPONSE_EVENT, unless the resource stops first.
    let c = ctx.clone();
    n.set("http_request", lua.create_function(move |_, t: Table| {
        let (side, res) = c()?;
        let url: String = t.get("url").map_err(|_| lua_err("PerformHttpRequest: the URL must be a string"))?;
        let method: Option<String> = t.get("method")?;
        let data: Option<mlua::LuaString> = t.get("data")?;
        let raw = t.get::<Option<bool>>("raw")?.unwrap_or(false);
        let body = data.map(|d| if raw { d.to_string_lossy().chars().map(|c| c as u8).collect() } else { d.as_bytes().to_vec() }).unwrap_or_default();
        if body.len() > sixm_http::MAX_REQUEST_BODY {
            return Err(lua_err(format!("PerformHttpRequest: the data is over {} bytes", sixm_http::MAX_REQUEST_BODY)));
        }
        let headers = headers_from(t.get("headers")?).map_err(|e| lua_err(format!("PerformHttpRequest: {e}")))?;
        let follow: Option<bool> = t.get("followLocation")?;
        let timeout: Option<f64> = t.get("timeout")?;
        let timeout = timeout.filter(|ms| ms.is_finite() && *ms > 0.0).map(|ms| Duration::from_millis(ms as u64));
        let req = Request { url, method: method.unwrap_or_default(), body, headers, follow: follow.unwrap_or(true), timeout };
        let mut http = side.http.borrow_mut();
        let id = http.client.submit(res.name(), req);
        if raw {
            http.raw.insert(id, res.name().to_string());
        }
        Ok(id as i64)
    })?)?;

    // http_handler(on): the resource has (or no longer has) a SetHttpHandler handler.
    let c = ctx.clone();
    n.set("http_handler", lua.create_function(move |_, on: bool| {
        let (side, res) = c()?;
        let mut h = side.http.borrow_mut();
        if on {
            h.handlers.insert(res.name().to_string());
        } else {
            h.handlers.remove(res.name());
        }
        Ok(())
    })?)?;

    // http_respond(id, status, headers, body): answers request `id`, once. False if it is no longer
    // waiting (answered, timed out, or not this resource's).
    let c = ctx;
    n.set("http_respond", lua.create_function(move |_, (id, status, headers, body): (i64, Option<i64>, Option<Table>, Option<mlua::LuaString>)| {
        let (side, res) = c()?;
        let id = id as u64;
        let mut h = side.http.borrow_mut();
        if !h.pending.get(&id).is_some_and(|p| p.resource == res.name()) {
            return Ok(false);
        }
        let p = h.pending.remove(&id).expect("checked above");
        drop(h);
        let status = status.unwrap_or(200);
        let reply = match (u16::try_from(status).ok().filter(|s| (100..=599).contains(s)), headers_from(headers)) {
            (None, _) => {
                res.log(true, format!("SetHttpHandler: {status} is not an HTTP status; answered 500"));
                Reply::text(500, "internal error")
            }
            (_, Err(e)) => {
                res.log(true, format!("SetHttpHandler: {e}; answered 500"));
                Reply::text(500, "internal error")
            }
            (Some(_), Ok(_)) if body.as_ref().is_some_and(|b| b.as_bytes().len() > MAX_REPLY_BODY) => {
                res.log(true, format!("SetHttpHandler: the answer is over {MAX_REPLY_BODY} bytes; answered 500"));
                Reply::text(500, "internal error")
            }
            (Some(status), Ok(headers)) => Reply { status, headers, body: body.map(|b| b.as_bytes().to_vec()).unwrap_or_default() },
        };
        let _ = p.reply.send(reply);
        Ok(true)
    })?)?;
    Ok(())
}

fn headers_value(h: &BTreeMap<String, String>) -> ScriptValue {
    ScriptValue::Table(h.iter().map(|(k, v)| (ScriptValue::str(k), ScriptValue::str(v))).collect())
}

/// FiveM's callback arguments: `(status, body, headers, error)`. A 4xx or 5xx answer has no body;
/// its body (or `HTTP <status>`) is the error instead. No answer at all is status 0.
pub(crate) fn response_args(id: u64, r: Response) -> Vec<ScriptValue> {
    let (body, error) = match (&r.error, r.status) {
        (Some(e), _) => (ScriptValue::Nil, ScriptValue::str(e)),
        (None, s) if s >= 400 => {
            let e = if r.body.is_empty() { ScriptValue::str(&format!("HTTP {s}")) } else { ScriptValue::Str(r.body.clone()) };
            (ScriptValue::Nil, e)
        }
        (None, _) => (ScriptValue::Str(r.body.clone()), ScriptValue::Nil),
    };
    vec![ScriptValue::Int(id as i64), ScriptValue::Int(i64::from(r.status)), body, headers_value(&r.headers), error]
}

/// The same for a `raw` request: the body always comes as the body, one character for each byte.
fn raw_args(id: u64, r: Response) -> Vec<ScriptValue> {
    let body: String = r.body.iter().map(|b| *b as char).collect();
    let error = r.error.as_deref().map_or(ScriptValue::Nil, ScriptValue::str);
    vec![ScriptValue::Int(id as i64), ScriptValue::Int(i64::from(r.status)), ScriptValue::str(&body), headers_value(&r.headers), error]
}

/// Delivers finished requests to their resources and gives up on handlers that never answered.
pub(crate) fn pump(side: &ServerSide, engine: &mut Engine) {
    let done = {
        let mut h = side.http.borrow_mut();
        let now = Instant::now();
        // The listener has answered 504 by now; forget them.
        h.pending.retain(|_, p| p.until > now);
        h.client.poll()
    };
    for d in done {
        let raw = side.http.borrow_mut().raw.remove(&d.id).is_some();
        let args = if raw { raw_args(d.id, d.response) } else { response_args(d.id, d.response) };
        engine.trigger_event_in(&d.owner, RESPONSE_EVENT, args);
    }
}

/// A request from the listener for `req.resource`'s handler. Answers 404 at once if it has none.
pub(crate) fn incoming(side: &ServerSide, engine: &mut Engine, req: Incoming) {
    let id = {
        let mut h = side.http.borrow_mut();
        if !h.handlers.contains(&req.resource) {
            let _ = req.reply.send(Reply::text(404, &format!("no handler: resource {} did not call SetHttpHandler", req.resource)));
            return;
        }
        h.next_in += 1;
        let id = h.next_in;
        h.pending.insert(id, Pending { resource: req.resource.clone(), reply: req.reply, until: Instant::now() + HANDLER_TIMEOUT });
        id
    };
    let headers = ScriptValue::Table(req.headers.iter().map(|(k, v)| (ScriptValue::str(k), ScriptValue::str(v))).collect());
    let args = vec![
        ScriptValue::Int(id as i64),
        ScriptValue::str(&req.method),
        ScriptValue::str(&req.path),
        headers,
        ScriptValue::Str(req.body),
        ScriptValue::str(&req.address),
    ];
    engine.trigger_event_in(&req.resource, REQUEST_EVENT, args);
}

/// The allowlist as a convar value (for the log at start).
pub fn describe(p: &Policy) -> String {
    let hosts: Vec<String> = p
        .allowed
        .iter()
        .map(|h| match h {
            HostPattern::Any => "*".to_string(),
            HostPattern::Exact(e) => e.clone(),
            HostPattern::Suffix(s) => format!("*{s}"),
        })
        .collect();
    format!(
        "hosts {}, private addresses {}, {} at once, responses up to {} bytes",
        if hosts.is_empty() { "none".into() } else { hosts.join(",") },
        if p.allow_private { "allowed" } else { "refused" },
        p.max_concurrent,
        p.max_response
    )
}
