//! Dropping permissions to an unprivileged user

use crate::eixrc::EixRc;
use crate::say_error;
use crate::tk::files::{cstr, get_gid_of, get_uid_of};
use crate::tk::fmt::tr;

/// Print an error on failure and return false if it is fatal.
pub fn drop_permissions(rc: &EixRc) -> bool {
    if try_drop(rc) {
        return true;
    }
    if rc.get_bool("NODROP_FATAL") {
        say_error!(tr("failed to drop permissions"));
        return false;
    }
    say_error!(tr("warning: failed to drop permissions"));
    true
}

fn try_drop(rc: &EixRc) -> bool {
    let positive = |key: &str| Some(rc.get_integer(key)).filter(|i| *i > 0);
    let user = rc.get("EIX_USER");
    let user_id = if user.is_empty() { None } else { get_uid_of(&user) };
    let uid = user_id.or_else(|| positive("EIX_UID"));
    let group = rc.get("EIX_GROUP");
    let group_id = if group.is_empty() { None } else { get_gid_of(&group) };
    let gid = group_id.or_else(|| positive("EIX_GID"));
    // SAFETY: All strings and pointers are valid for the duration of the calls.
    unsafe {
        let force_success = match rc.get_bool_text("REQUIRE_DROP", &["root"]) {
            i if i < 0 => libc::getuid() != 0,
            i => i == 0,
        };
        let mut success = true;
        if let Some(gid) = gid {
            let unneeded = libc::getgid() == gid;
            success &= libc::setgid(gid) == 0 || unneeded;
            let unneeded = libc::getegid() == gid;
            success &= libc::setegid(gid) == 0 || unneeded;
            // These are expected to fail if we are already uid
            libc::setgroups(1, &gid);
            if user_id.is_some() {
                libc::initgroups(cstr(&user).as_ptr(), gid);
            }
        }
        if let Some(uid) = uid {
            let unneeded = libc::getuid() == uid;
            success &= libc::setuid(uid) == 0 || unneeded;
            let unneeded = libc::geteuid() == uid;
            success &= libc::seteuid(uid) == 0 || unneeded;
        }
        force_success || success
    }
}
