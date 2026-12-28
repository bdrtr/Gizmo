//! The relay two players meet at when neither can be reached: `gizmo-relay [ADDRESS]`, on a machine with
//! an address of its own on the internet and that UDP port open to it. See `client_server::relay`.

use gizmo_net::client_server::relay::{Relay, RelayLimits};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "0.0.0.0:5018".to_owned());
    if address.starts_with('-') {
        println!("gizmo-relay [ADDRESS]    (0.0.0.0:5018)");
        return Ok(());
    }
    let mut relay = Relay::open(&address, RelayLimits::default())?;
    println!("gizmo-relay: listening on {}", relay.address()?);
    let mut told = 0;
    loop {
        relay.serve(Duration::from_secs(10))?;
        if relay.sessions() != told {
            told = relay.sessions();
            println!("gizmo-relay: {told} sessions");
        }
    }
}
