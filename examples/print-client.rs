//! Exercises the Print backend the way a real application would.
//!
//! `busctl` and `gdbus` cannot pass a file descriptor, so the `Print` method is
//! untestable from the shell. This does the full two-step: PreparePrint to get
//! a token, then Print with an fd and that token.
//!
//!     cargo run --example print-client -- <file-to-print> [key=value ...]
//!
//! Pass `--bad-token` to skip PreparePrint and call Print with a token the
//! daemon has never issued, which must make it prompt rather than fail.

use std::collections::HashMap;

use zbus::zvariant::{ObjectPath, OwnedValue, Value};

const DEST: &str = "org.freedesktop.impl.portal.desktop.void";
const PATH: &str = "/org/freedesktop/portal/desktop";
const IFACE: &str = "org.freedesktop.impl.portal.Print";

type Vardict = HashMap<String, OwnedValue>;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    futures_lite::future::block_on(run())
}

async fn prepare(
    conn: &zbus::Connection,
    settings: &Vardict,
) -> Result<u32, Box<dyn std::error::Error>> {
    let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/pc/prepare")?;
    let empty = HashMap::<String, OwnedValue>::new();
    let (response, results): (u32, Vardict) = conn
        .call_method(
            Some(DEST),
            PATH,
            Some(IFACE),
            "PreparePrint",
            &(&handle, "print-client", "", "Test", settings, &empty, &empty),
        )
        .await?
        .body()
        .deserialize()?;

    println!("PreparePrint -> response {response}");
    for (k, v) in &results {
        println!("  {k} = {v:?}");
    }
    results
        .get("token")
        .and_then(|v| u32::try_from(v.clone()).ok())
        .ok_or_else(|| "PreparePrint returned no token".into())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    let bad_token = argv.iter().any(|a| a == "--bad-token");
    argv.retain(|a| a != "--bad-token");
    let mut args = argv.into_iter();
    let file = args.next().ok_or("usage: print-client <file> [key=value ...]")?;

    let mut settings: Vardict = HashMap::new();
    for kv in args {
        let (k, v) = kv.split_once('=').ok_or("arguments must be key=value")?;
        settings.insert(k.to_owned(), OwnedValue::try_from(Value::from(v.to_owned()))?);
    }

    let conn = zbus::Connection::session().await?;

    let token = if bad_token {
        println!("skipping PreparePrint; using a token the daemon never issued");
        0xDEADBEEFu32
    } else {
        prepare(&conn, &settings).await?
    };

    let fd = std::fs::File::open(&file)?;
    let mut options: Vardict = HashMap::new();
    options.insert("token".to_owned(), OwnedValue::try_from(Value::from(token))?);

    let print_handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/pc/print")?;
    let (response, results): (u32, Vardict) = conn
        .call_method(
            Some(DEST),
            PATH,
            Some(IFACE),
            "Print",
            &(&print_handle, "print-client", "", "Test", zbus::zvariant::Fd::from(&fd), &options),
        )
        .await?
        .body()
        .deserialize()?;

    println!("Print -> response {response} {results:?}");
    Ok(())
}
