//! How much `unsafe` each crate of a build has, after macro expansion.
//!
//! core/no_unsafe.py runs `cargo check` with this program as RUSTC_WRAPPER. Each
//! crate cargo compiles is first expanded by rustc and its tokens searched, so
//! `unsafe` that comes from another crate's macro is seen, which
//! `forbid(unsafe_code)` lets through. Then the compiler runs as asked.
//!
//! One file for each compilation in $NO_UNSAFE_LOG, one line in it:
//! `PACKAGE VERSION crate|build COUNT`. `build`: what runs while the crate is
//! built (a build script, a procedural macro and what they use).
//! $NO_UNSAFE_ONLY: the packages to look at, if not all.
//! What cannot be expanded or parsed stops the build: nothing passes unseen.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::process::{Command, ExitCode, Stdio};
use std::{env, fs, path::Path};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some((rustc, args)) = args.split_first() else {
        eprintln!("no-unsafe: a wrapper of rustc, run by core/no_unsafe.py");
        return ExitCode::from(2);
    };
    if let Err(e) = look(rustc, args) {
        eprintln!("no-unsafe: {e}");
        return ExitCode::from(2);
    }
    match Command::new(rustc).args(args).status() {
        Ok(s) => ExitCode::from(s.code().map_or(101, |c| c as u8)),
        Err(e) => {
            eprintln!("no-unsafe: {rustc}: {e}");
            ExitCode::from(2)
        }
    }
}

/// Expands the crate and writes its line. (Not for a compiler run that is not
/// cargo's own: cargo asking for the target's facts, a build script trying what
/// the compiler can do. Cargo's own all have the message format.)
fn look(rustc: &str, args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a.starts_with('@')) {
        return Err("the arguments are in a file, which is not read".into());
    }
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    let Some(name) = value("--crate-name").filter(|n| *n != "___") else { return Ok(()) };
    if !args.iter().any(|a| a.starts_with("--error-format")) {
        return Ok(());
    }
    let only = env::var("NO_UNSAFE_ONLY").unwrap_or_default();
    if !only.is_empty() && !env::var("CARGO_PKG_NAME").is_ok_and(|p| only.split(' ').any(|o| o == p)) {
        return Ok(());
    }
    let out = Command::new(rustc)
        .args(args)
        .arg("-Zunpretty=expanded")
        .env("RUSTC_BOOTSTRAP", "1") // (for this look only, not for the build)
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("{rustc}: {e}"))?;
    if !out.status.success() {
        // (the compiler's own run may say why; one that passes without this look must not)
        let ok = Command::new(rustc).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status();
        return match ok {
            Ok(s) if !s.success() => Ok(()),
            _ => Err(format!("{name} compiles but cannot be expanded")),
        };
    }
    let text = String::from_utf8(out.stdout).map_err(|e| format!("{name}: {e}"))?;
    let tokens: TokenStream = text.parse().map_err(|e| format!("{name}: its expanded code cannot be read: {e}"))?;
    let var = |k: &str| env::var(k).map_err(|_| format!("{name}: cargo did not say {k}"));
    let kind = if args.iter().any(|a| a == "--target") { "crate" } else { "build" };
    let line = format!("{} {} {kind} {}\n", var("CARGO_PKG_NAME")?, var("CARGO_PKG_VERSION")?, count(tokens));
    let file = Path::new(&var("NO_UNSAFE_LOG")?).join(format!("{name}-{}", std::process::id()));
    fs::write(&file, line).map_err(|e| format!("{}: {e}", file.display()))
}

/// Counts `unsafe`, and what is as dangerous without the word: a foreign
/// block and the attributes that name symbols, in the older editions,
/// assembly beside the functions, and the file by which a
/// program can write its own memory in safe Rust.
fn count(tokens: TokenStream) -> usize {
    let t: Vec<TokenTree> = tokens.into_iter().collect();
    let ident = |i: usize, s: &str| matches!(t.get(i), Some(TokenTree::Ident(x)) if x == s);
    let punct = |i: usize, c: char| matches!(t.get(i), Some(TokenTree::Punct(p)) if p.as_char() == c);
    let brace = |i: usize| matches!(t.get(i), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace);
    let mut n = 0;
    for i in 0..t.len() {
        match &t[i] {
            TokenTree::Ident(x) if x == "unsafe" => n += !of_a_std_derive(&t[i + 1..]) as usize,
            TokenTree::Ident(x) if x == "extern" => {
                let foreign = brace(i + 1) || matches!(t.get(i + 1), Some(TokenTree::Literal(_))) && brace(i + 2);
                n += (foreign && !(i > 0 && ident(i - 1, "unsafe"))) as usize;
            }
            TokenTree::Ident(x) if x == "global_asm" || x == "naked_asm" => n += punct(i + 1, '!') as usize,
            TokenTree::Literal(l) => {
                n += is_memory(&l.to_string()) as usize;
            }
            TokenTree::Group(g) => {
                let attribute = i > 0 && (punct(i - 1, '#') || i > 1 && punct(i - 1, '!') && punct(i - 2, '#'));
                if attribute && let Some(TokenTree::Ident(a)) = g.stream().into_iter().next() {
                    n += ["no_mangle", "export_name", "link_section"].contains(&a.to_string().as_str()) as usize;
                }
                n += count(g.stream());
            }
            _ => {}
        }
    }
    n
}

/// Whether a text names a process's memory as Linux has it as a file.
fn is_memory(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || "/{}_.-".contains(c)))
        .any(|w| w.starts_with("/proc/") && w.ends_with("/mem") || w == "/dev/mem" || w == "/dev/kmem")
}

/// The two things `std`'s own derives write after `unsafe`: the end of a
/// `match` that PartialEq and its like cannot reach, and the marker that
/// Clone with Copy adds. Stable Rust accepts neither from anybody else: both
/// paths are unstable.
fn of_a_std_derive(after: &[TokenTree]) -> bool {
    let text = |t: &TokenTree| t.to_string().replace(char::is_whitespace, "");
    match after.first() {
        Some(t @ TokenTree::Group(_)) => text(t) == "{::core::intrinsics::unreachable()}",
        Some(TokenTree::Ident(x)) if x == "impl" => {
            let head = after[1..].iter().take_while(|t| !matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace));
            head.map(text).collect::<String>().contains("::core::clone::TrivialClonefor")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    fn count(s: &str) -> usize {
        super::count(s.parse().unwrap())
    }

    #[test]
    fn what_is_counted() {
        assert_eq!(count("fn f() { unsafe { g() } }"), 1);
        assert_eq!(count("unsafe fn f() {} unsafe impl Send for X {}"), 2);
        assert_eq!(count("macro_rules! m { () => { unsafe { g() } } }"), 1);
        assert_eq!(count("extern \"C\" { fn g(); } extern { fn h(); } unsafe extern \"C\" { fn i(); }"), 3);
        assert_eq!(count("#[no_mangle] fn f() {} #[unsafe(no_mangle)] fn g() {} #![export_name = \"x\"]"), 3);
        assert_eq!(count("core::arch::global_asm!(\"nop\");"), 1);
        assert_eq!(count("fn f() { std::fs::write(\"/proc/self/mem\", [0]) }"), 1);
        assert_eq!(count("fn f() { std::fs::read(format!(\"/proc/{pid}/mem\")) }"), 1);
    }

    #[test]
    fn what_is_not() {
        assert_eq!(count("#![forbid(unsafe_code)] // unsafe\nfn f() -> &'static str { \"unsafe { }\" }"), 0);
        assert_eq!(count("fn f() { std::fs::read(\"/proc/self/status\") } #[doc = \"in /mem\"] fn g() {}"), 0);
        assert_eq!(count("extern crate core; extern \"C\" fn f() {} fn unsafe_name() {}"), 0);
        assert_eq!(count("match x { _ => unsafe { ::core::intrinsics::unreachable() } }"), 0);
        assert_eq!(count("unsafe impl<T: Copy> ::core::clone::TrivialClone for X<T> { }"), 0);
    }

    #[test]
    fn a_derive_beside_it_hides_nothing() {
        assert_eq!(count("unsafe impl Send for X {} impl ::core::clone::TrivialClone for X {}"), 1);
        assert_eq!(count("unsafe { ::core::intrinsics::unreachable(); g() }"), 1);
    }
}
