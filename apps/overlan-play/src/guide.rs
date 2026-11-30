//! Guided start for testers: drop a game on `overlan-play.exe` and answer
//! two questions in the console. Overlan itself will start the player with
//! full arguments instead; this exists so the first tests need no setup.

use std::io::{self, BufRead, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::cli::Args;

/// Ports the guided start uses (the defaults).
const ROLLBACK_PORT: u16 = 7310;
const LINK_PORT: u16 = 7311;
/// Remembers the friend's address between runs, next to the program.
const LAST_PEER_FILE: &str = "ultimo-amigo.txt";

/// The game when the program was started with only a file (drag and drop).
pub(crate) fn dropped_game() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    let first = PathBuf::from(args.next()?);
    (args.next().is_none() && first.is_file()).then_some(first)
}

/// Asks how to play `game` and returns the arguments for it.
pub(crate) fn ask(game: &Path) -> Result<Args> {
    let dir = program_dir()?;
    let ext = game
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let link = match ext.as_str() {
        "sfc" | "smc" => false,
        "gba" => true,
        _ => bail!("este archivo no es un juego de SNES (.sfc/.smc) ni de GBA (.gba)"),
    };
    let core = dir.join("cores").join(if link {
        "gpsp_libretro.dll"
    } else {
        "snes9x_libretro.dll"
    });

    say("");
    say("  Overlan Play · prueba");
    say(&format!(
        "  Juego: {}",
        game.file_stem().unwrap_or_default().to_string_lossy()
    ));
    say("");
    say("  1) Yo creo la partida");
    say("  2) Me uno a la partida de mi amigo");
    let hosting = loop {
        match prompt("  Escribe 1 o 2 y pulsa Enter: ")?.as_str() {
            "1" => break true,
            "2" => break false,
            _ => {}
        }
    };

    let mut args = Args::bare(core, game.to_path_buf());
    if link {
        let save = game.with_extension("sav");
        if save.is_file() {
            args.save = Some(save);
        }
        if hosting {
            args.link_host = true;
            say("");
            say("  Dile a tu amigo que se una con tu IP de Overlan.");
        } else {
            args.link_join = Some(SocketAddr::new(ask_peer(&dir)?, LINK_PORT));
        }
    } else {
        args.peer = Some(SocketAddr::new(ask_peer(&dir)?, ROLLBACK_PORT));
        args.player = Some(if hosting { 1 } else { 2 });
    }
    say("");
    say("  Abriendo el juego. La ventana dirá «Jugando juntos» cuando estén conectados.");
    say("  Cierra la ventana del juego para terminar.");
    Ok(args)
}

/// Keeps the console open until the tester has read it.
pub(crate) fn finish(result: &Result<()>) {
    say("");
    match result {
        Ok(()) => say("  Listo."),
        Err(error) => say(&format!("  Algo falló: {error:#}")),
    }
    say("  Si algo salió mal, envía el archivo «registro.txt» de esta carpeta.");
    let _ = prompt("  Pulsa Enter para cerrar.");
}

/// Where the program, its cores and its log live.
pub(crate) fn program_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot find the program's folder")?;
    Ok(exe.parent().map(Path::to_path_buf).unwrap_or_default())
}

fn ask_peer(dir: &Path) -> Result<IpAddr> {
    let remembered = std::fs::read_to_string(dir.join(LAST_PEER_FILE))
        .ok()
        .and_then(|text| text.trim().parse::<IpAddr>().ok());
    say("");
    say("  IP de Overlan de tu amigo (en Overlan, toca su nombre y copia la IP).");
    loop {
        let question = match remembered {
            Some(ip) => format!("  IP de tu amigo [Enter = {ip}]: "),
            None => "  IP de tu amigo: ".to_owned(),
        };
        let answer = prompt(&question)?;
        let ip = match (parse_ip(&answer), remembered) {
            (Some(ip), _) => ip,
            (None, Some(ip)) if answer.is_empty() => ip,
            _ => {
                say("  Esa IP no es válida. Ejemplo: 10.88.0.5");
                continue;
            }
        };
        let _ = std::fs::write(dir.join(LAST_PEER_FILE), ip.to_string());
        return Ok(ip);
    }
}

/// An IP address, tolerating spaces and a pasted `:port`.
fn parse_ip(text: &str) -> Option<IpAddr> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    text.parse::<IpAddr>()
        .ok()
        .or_else(|| text.parse::<SocketAddr>().ok().map(|a| a.ip()))
}

#[allow(clippy::print_stdout)] // this is the console conversation
fn say(line: &str) {
    println!("{line}");
}

#[allow(clippy::print_stdout)] // this is the console conversation
fn prompt(question: &str) -> Result<String> {
    print!("{question}");
    io::stdout().flush()?;
    let mut answer = String::new();
    if io::stdin().lock().read_line(&mut answer)? == 0 {
        bail!("no hay consola para responder");
    }
    Ok(answer.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_addresses_are_accepted() {
        assert_eq!(parse_ip(" 10.88.0.5 "), "10.88.0.5".parse().ok());
        assert_eq!(parse_ip("10.88.0.5:7310"), "10.88.0.5".parse().ok());
        assert_eq!(parse_ip("diez"), None);
        assert_eq!(parse_ip(""), None);
    }
}
