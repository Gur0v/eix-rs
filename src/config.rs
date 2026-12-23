//! Defaults which can be changed when building, e.g. CFG_EIX_USER=root cargo build

macro_rules! config {
    ($($name:ident = $default:expr;)*) => {
        $(pub const $name: &str = match option_env!(concat!("CFG_", stringify!($name))) {
            Some(value) => value,
            None => $default,
        };)*
    };
}

config! {
    SYSCONFDIR = "/etc";
    LOCALEDIR = "/usr/share/locale";
    EIX_CACHEFILE = "/var/cache/eix/portage.eix";
    EIX_PREVIOUS = "/var/cache/eix/previous.eix";
    EIX_REMOTECACHEFILE1 = "/var/cache/eix/remote.eix";
    EIX_REMOTECACHEFILE2 = "/var/cache/eix/remote2.eix";
    EIX_REMOTEARCHIVE1 = "/var/cache/eix/remote.tar.bz2";
    EIX_REMOTEARCHIVE2 = "/var/cache/eix/remote2.tar.bz2";
    PORTDIR_DEFAULT = "/var/db/repos/gentoo";
    PORTDIR_CACHE_METHOD = "metadata-md5-or-flat";
    EIX_USER = "portage";
    EIX_GROUP = "%{EIX_USER}";
    EIX_UID = "250";
    EIX_GID = "%{EIX_UID}";
    EPREFIX_DEFAULT = "";
    EIX_PREFIX_DEFAULT = "";
    ROOT_DEFAULT = "";
    PORTAGE_ROOTPATH_DEFAULT = "";
    ARCH_DEFAULT = "";
    LEVENSHTEIN_DISTANCE_DEFAULT = "2";
    ALWAYS_ACCEPT_KEYWORDS_DEFAULT = "false";
    DEP_DEFAULT = "true";
    SRC_URI_DEFAULT = "true";
    REQUIRED_USE_DEFAULT = "true";
}
