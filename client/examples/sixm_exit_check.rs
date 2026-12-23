//! SixM: checks `sixm::exit` end to end, without the game.
//!
//!   cargo run --release -p revived --example sixm_exit_check
//!
//! The parent binds a UDP socket and starts itself as a child. The child wraps its own exe's
//! `TerminateProcess` import (`revived::sixm::exit::install`), arms a parting Bye to the parent, and
//! ends itself with `TerminateProcess(GetCurrentProcess())`, as VODKA does. The parent passes if a Bye
//! arrives, and fails if the child ends without sending one.

use std::net::UdpSocket;
use std::time::Duration;

use revived_net::proto::{Message, Packet};
use revived_net::raw;

fn child(port: u16) -> ! {
    // SIXM_EXIT_SKIP=1 leaves the import alone: the check must then fail (no Bye).
    if std::env::var("SIXM_EXIT_SKIP").as_deref() != Ok("1") {
        let note = revived::sixm::exit::install().expect("install");
        eprintln!("child: {note}");
    }
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    revived::core::parting::arm(sock, ([127, 0, 0, 1], port).into(), raw(Message::Bye { reason: 3 }).encode().unwrap());
    // SAFETY: ends this process, as VODKA's `end()` does.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0);
    }
    unreachable!("TerminateProcess returned");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(port) = args.get(2).filter(|_| args[1] == "--child") {
        child(port.parse().unwrap());
    }
    let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let port = rx.local_addr().unwrap().port();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--child", &port.to_string()])
        .status()
        .unwrap();
    let mut buf = [0u8; 64];
    match rx.recv_from(&mut buf) {
        Ok((n, _)) => {
            let msg = Packet::decode(&buf[..n]).map(|p| p.msg);
            println!("child ended ({status}); received {msg:?}");
            assert!(matches!(msg, Ok(Message::Bye { reason: 3 })), "not the Bye");
            println!("PASS: the Bye went out before TerminateProcess");
        }
        Err(e) => {
            println!("FAIL: child ended ({status}) and no Bye arrived ({e})");
            std::process::exit(1);
        }
    }
}
