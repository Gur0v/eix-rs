//! Execution of ebuild or ebuild.sh to get the metadata of an ebuild

use super::{Env, Repo};
use crate::f;
use crate::portage::package::Package;
use crate::portage::version::Version;
use crate::tk::files::{cstr, is_file, is_pure_file};
use crate::tk::fmt::{flush, tr};
use crate::tk::strutil::{SHELLSPECIAL, escape_string, join};
use crate::tk::varsreader::Vars;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

/// The exit status of a child which could not be started
const EXEC_FAILED: i32 = 127;

static GOT_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(signal: libc::c_int) {
    GOT_SIGNAL.store(signal, Relaxed);
}

/// Remembers signals instead of being terminated while this exists
struct SignalGuard(Vec<(i32, libc::sighandler_t)>);

impl SignalGuard {
    fn new() -> Self {
        GOT_SIGNAL.store(0, Relaxed);
        let mut old = Vec::new();
        for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
            // SAFETY: the handler only stores an atomic.
            unsafe {
                let handler = on_signal as extern "C" fn(libc::c_int);
                let previous = libc::signal(signal, handler as libc::sighandler_t);
                if previous == libc::SIG_IGN {
                    libc::signal(signal, libc::SIG_IGN);
                } else {
                    old.push((signal, previous));
                }
            }
        }
        SignalGuard(old)
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        for (signal, handler) in &self.0 {
            // SAFETY: restores the previous handler
            unsafe { libc::signal(*signal, *handler) };
        }
    }
}

/// The variables which portage would set for the version of the ebuild
pub fn ebuild_vars(
    env: &Env,
    repo: &Repo,
    pkg: &Package,
    version: &Version,
    dir: &str,
    ebuild: &str,
) -> Vars {
    let mut vars = Vars::new();
    let mut set = |key: &str, value: String| {
        vars.insert(key.to_string(), value);
    };
    if let Ok(path) = std::env::var("PATH") {
        set("PATH", path);
    }
    let root = std::env::var("ROOT").ok();
    let eroot = root.clone().unwrap_or_default() + repo.port_prefix();
    set("ROOT", root.unwrap_or_else(|| "/".to_string()));
    if let Some(prefix) = &repo.port_prefix {
        set("EPREFIX", prefix.clone());
        set("EROOT", eroot.clone());
    }
    set("ECLASSDIR", format!("{eroot}{}/eclass", env.ps.get("PORTDIR")));
    // The variables of portage can override the above variables.
    env.ps.vars.iter().for_each(|(k, v)| set(k, v.clone()));
    let name = &pkg.name;
    let full = version.full();
    let is_revision = |r: &str| r.bytes().all(|c| c.is_ascii_digit());
    let (main, revision) = match full.rsplit_once("-r") {
        Some((main, r)) if is_revision(r) => (main, format!("r{r}")),
        _ => (full.as_str(), "r0".to_string()),
    };
    set("EBUILD", ebuild.to_string());
    set("O", dir.to_string());
    set("FILESDIR", format!("{dir}/files"));
    set("EBUILD_PHASE", "depend".to_string());
    set("CATEGORY", pkg.category.clone());
    set("PN", name.clone());
    set("PVR", full.clone());
    set("PF", format!("{name}-{full}"));
    set("PR", revision);
    set("PV", main.to_string());
    set("P", format!("{name}-{main}"));
    vars
}

fn portageq(env: &Env, var: &str) -> Option<String> {
    let output = Command::new("portageq").args(["envvar", var]).stderr(Stdio::inherit()).output();
    let output = output.ok().filter(|o| o.status.success() && !o.stdout.is_empty());
    if output.is_none() {
        env.error(&tr("portageq failed"));
    }
    let mut value = String::from_utf8_lossy(&output?.stdout).into_owned();
    value.pop();
    Some(value)
}

/// The temporary file to which the metadata is written; it is removed when it is dropped.
pub struct TempFile<'a> {
    pub path: String,
    env: &'a Env<'a>,
}

impl Drop for TempFile<'_> {
    fn drop(&mut self) {
        let msg = if !is_pure_file(&self.path) {
            "tempfile %s is not a file"
        } else if std::fs::remove_file(&self.path).is_err() {
            "cannot unlink tempfile %s"
        } else if is_file(&self.path) {
            "tempfile %s still there after unlink"
        } else {
            return;
        };
        self.env.error(&f!(tr(msg), self.path));
    }
}

/// The ebuild to execute
pub struct Ebuild<'a> {
    pub path: &'a str,
    pub dir: &'a str,
    pub eapi: &'a str,
    pub pkg: &'a Package,
    pub version: &'a Version,
}

/// Get the metadata from ebuild.sh (or from the ebuild program if !use_sh).
/// Errors are already reported.
pub fn execute<'a>(env: &'a Env, repo: &Repo, use_sh: bool, e: &Ebuild) -> Option<TempFile<'a>> {
    let paths = || {
        let bin = portageq(env, "PORTAGE_BIN_PATH")?;
        Some([bin, portageq(env, "PORTAGE_PYM_PATH")?])
    };
    let paths = if use_sh { Some(env.portage_paths.get_or_init(paths).as_ref()?) } else { None };
    // Declared first to raise the signal only after cleaning up
    let guard = SignalGuard::new();
    let (program, mut command, temp, file);
    if let Some([bin, pym]) = paths {
        let (path, f) = make_tempfile(env)?;
        temp = TempFile { path, env };
        program = format!("{bin}/ebuild.sh");
        command = Command::new(&program);
        command.arg("depend").env_clear();
        command.envs(environment(env, repo, e, [bin, pym], &temp.path, &f));
        file = Some(f);
    } else {
        temp = TempFile { path: env.rc.get("EBUILD_DEPEND_TEMP"), env };
        program = "ebuild".to_string();
        command = Command::new(&program);
        command.args([e.path, "depend"]);
        file = None;
    }
    flush();
    let status = command.status();
    drop(file);
    drop(guard);
    let mut signal = GOT_SIGNAL.load(Relaxed);
    let msg = if signal != 0 {
        f!(tr("got signal %s"), signal)
    } else {
        match status.map(|s| (s.code(), s.signal())) {
            Ok((Some(0), _)) => return Some(temp),
            Err(_) | Ok((Some(EXEC_FAILED), _)) => f!(tr("could not start %s"), program),
            Ok((Some(status), _)) => f!(tr("ebuild failed with status %s"), status),
            Ok((None, Some(s))) => {
                signal = s;
                f!(tr("ebuild got signal %s"), s)
            }
            Ok((None, None)) => tr("child aborted in a strange way"),
        }
    };
    env.error(&msg);
    drop(temp);
    if signal != 0 {
        // SAFETY: trivial
        unsafe { libc::raise(signal) };
    }
    None
}

fn make_tempfile(env: &Env) -> Option<(String, File)> {
    let mut dir = env.rc.get("EIX_TMPDIR");
    if dir.is_empty() {
        dir = "/tmp".to_string();
    }
    let mut path = cstr(&format!("{dir}/ebuild-cache.XXXXXXXX")).into_bytes_with_nul();
    // SAFETY: path is a writable NUL-terminated string.
    let fd = unsafe { libc::mkstemp(path.as_mut_ptr().cast()) };
    if fd == -1 {
        env.error(&tr("creation of tempfile failed"));
        return None;
    }
    path.pop();
    // SAFETY: the file descriptor is new. The child inherits it.
    Some((String::from_utf8_lossy(&path).into_owned(), unsafe { File::from_raw_fd(fd) }))
}

fn environment(
    env: &Env,
    repo: &Repo,
    e: &Ebuild,
    [bin, pym]: [&String; 2],
    temp: &str,
    file: &File,
) -> Vars {
    let mut vars = ebuild_vars(env, repo, e.pkg, e.version, e.dir, e.path);
    let path = repo.port_prefix().to_string() + &repo.path;
    let others = env.ps.repos.iter().map(|r| r.path()).filter(|p| *p != path);
    let locations = std::iter::once(path.as_str()).chain(others);
    let locations = join(locations.map(|p| escape_string(p, SHELLSPECIAL)), " ");
    let mut set = |key: &str, value: &str| {
        vars.insert(key.to_string(), value.to_string());
    };
    set("dbkey", temp);
    let rootpath = env.rc.get("PORTAGE_ROOTPATH");
    if !rootpath.is_empty() {
        set("PORTAGE_ROOTPATH", &rootpath);
    }
    set("EAPI", e.eapi);
    set("PORTAGE_BIN_PATH", bin);
    set("PORTAGE_PYM_PATH", pym);
    set("PORTAGE_REPO_NAME", &repo.label);
    set("PORTAGE_PIPE_FD", &file.as_raw_fd().to_string());
    set("PORTAGE_ECLASS_LOCATIONS", &locations);
    set("PORTDIR_OVERLAY", env.ps.get("PORTDIR_OVERLAY"));
    let tmpdir = env.rc.get("EIX_TMPDIR");
    if tmpdir.is_empty() {
        vars.remove("TMPDIR");
    } else {
        set("TMPDIR", &tmpdir);
    }
    vars
}
