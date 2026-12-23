//! eix: Search and query ebuilds; this is a port of the original program in C++.

mod cache;
mod config;
mod db;
mod diff;
mod drop_permissions;
mod eix;
mod eixrc;
mod header;
mod output;
mod portage;
mod search;
mod tk;
mod tools;
mod update;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    // SAFETY: This is called before any other output; writing into a closed pipe should terminate.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    tk::fmt::init_i18n();
    let mut os_args = std::env::args_os();
    let path = os_args.next().unwrap_or_default().to_string_lossy().into_owned();
    let os_args: Vec<_> = os_args.collect();
    let args: Vec<_> = os_args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let program = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    // The program is selected by the name under which it is called.
    let lower = program.to_ascii_lowercase();
    let is = |s: &str| lower.contains(s);
    let status = if is("diff") {
        diff::run(&args, program)
    } else if is("update") {
        update::run(&args, program)
    } else if is("drop") || is("perm") {
        tools::drop_permissions_and_exec(os_args, program)
    } else if is("mask") {
        tools::masked_packages(&args, program)
    } else if is("header") {
        header::run(&args, program)
    } else if is("vers") {
        tools::versionsort(&args)
    } else {
        eix::run(&args, program)
    };
    tk::fmt::exit(status);
}
