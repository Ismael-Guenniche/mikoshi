//! La dirección de este PC en Tailscale.

use anyhow::{bail, Context, Result};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// La que tenga ahora. Falla si Tailscale no está instalado o está apagado.
pub fn ip() -> Result<Ipv4Addr> {
    let mut command = Command::new(program());
    command.args(["ip", "-4"]).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().context("No encuentro Tailscale")?;
    match find(&String::from_utf8_lossy(&output.stdout)) {
        Some(ip) => Ok(ip),
        None => bail!("Tailscale no está conectado"),
    }
}

/// El instalador de Windows lo deja aquí. Si no está, el del PATH.
fn program() -> PathBuf {
    std::env::var_os("ProgramFiles")
        .map(|folder| PathBuf::from(folder).join("Tailscale").join("tailscale.exe"))
        .filter(|path| path.exists())
        .unwrap_or_else(|| "tailscale".into())
}

fn find(output: &str) -> Option<Ipv4Addr> {
    output.lines().filter_map(|line| line.trim().parse().ok()).find(|ip| contains(*ip))
}

/// Si la dirección es de una red de Tailscale: 100.64.0.0/10.
pub fn contains(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_vale_una_direccion_de_tailscale() {
        assert_eq!(find("100.101.102.103\r\n"), Some(Ipv4Addr::new(100, 101, 102, 103)));
        assert_eq!(find("aviso\n192.168.1.5\n100.64.0.1\n"), Some(Ipv4Addr::new(100, 64, 0, 1)));
        for bad in ["", "0.0.0.0", "192.168.1.5", "100.63.0.1", "100.128.0.1", "127.0.0.1", "fd7a::1", "no current Tailscale IPs"] {
            assert_eq!(find(bad), None, "{bad}");
        }
    }
}
