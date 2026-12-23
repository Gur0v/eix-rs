//! Creation of the tests from the command line of eix

use crate::db::{DbHeader, OVTEST_ALL};
use crate::eixrc::{EixRc, LocalMode};
use crate::portage::mask::{Mask, MaskType};
use crate::portage::mask_list::MaskList;
use crate::portage::settings::PortageSettings;
use crate::portage::version::{PROPERTIES, Parsed, RESTRICT, red};
use crate::search::algorithm::Kind;
use crate::search::defaults::default_fuzzy;
use crate::search::matchtree::MatchTree;
use crate::search::packagetest::{Obsolete, PackageTest, field, ins, stable};
use crate::tk::args::Param;
use crate::tk::strutil::{atou, is_numeric, words};
use std::io::BufRead;

/// The options for the tests with a possible short option
pub const OPTIONS: &[(&str, char)] = &[
    ("installed", 'I'),
    ("multi-installed", 'i'),
    ("slotted", '1'),
    ("slots", '2'),
    ("upgrade", 'u'),
    ("upgrade+", '\0'),
    ("upgrade-", '\0'),
    ("stable", '\0'),
    ("testing", '\0'),
    ("non-masked", '\0'),
    ("binary", '\0'),
    ("world-file", '\0'),
    ("world-set", '\0'),
    ("world", '\0'),
    ("selected-file", '\0'),
    ("selected-set", '\0'),
    ("selected", '\0'),
    ("system", '\0'),
    ("profile", '\0'),
    ("stable+", '\0'),
    ("testing+", '\0'),
    ("non-masked+", '\0'),
    ("system+", '\0'),
    ("profile+", '\0'),
    ("stable-", '\0'),
    ("testing-", '\0'),
    ("non-masked-", '\0'),
    ("system-", '\0'),
    ("profile-", '\0'),
    ("installed-unstable", '\0'),
    ("installed-testing", '\0'),
    ("installed-masked", '\0'),
    ("overlay", 'O'),
    ("installed-overlay", 'J'),
    ("nonvirtual", '\0'),
    ("virtual", '\0'),
    ("installed-in-some-overlay", '\0'),
    ("restrict-fetch", '\0'),
    ("restrict-mirror", '\0'),
    ("restrict-primaryuri", '\0'),
    ("restrict-binchecks", '\0'),
    ("restrict-strip", '\0'),
    ("restrict-test", '\0'),
    ("restrict-userpriv", '\0'),
    ("restrict-installsources", '\0'),
    ("restrict-bindist", '\0'),
    ("restrict-parallel", '\0'),
    ("properties-interactive", '\0'),
    ("properties-live", '\0'),
    ("properties-virtual", '\0'),
    ("properties-set", '\0'),
    ("dup-packages", 'd'),
    ("dup-versions", 'D'),
    ("test-obsolete", 'T'),
    ("pipe", '|'),
    ("pipe-mask", '\0'),
    ("fuzzy", 'f'),
    ("regex", 'r'),
    ("regex-case", '\0'),
    ("exact", 'e'),
    ("pattern", 'p'),
    ("begin", 'b'),
    ("substring", 'z'),
    ("end", '\0'),
    ("any", 'y'),
    ("name", 's'),
    ("src-uri", '\0'),
    ("eapi", '\0'),
    ("installed-eapi", '\0'),
    ("slot", '\0'),
    ("fullslot", '\0'),
    ("installed-slot", '\0'),
    ("installed-fullslot", '\0'),
    ("category", 'C'),
    ("category-name", 'A'),
    ("description", 'S'),
    ("license", 'L'),
    ("homepage", 'H'),
    ("deps", '\0'),
    ("depend", '\0'),
    ("rdepend", '\0'),
    ("pdepend", '\0'),
    ("bdepend", '\0'),
    ("idepend", '\0'),
    ("available-deps", '\0'),
    ("available-depend", '\0'),
    ("available-rdepend", '\0'),
    ("available-pdepend", '\0'),
    ("available-bdepend", '\0'),
    ("available-idepend", '\0'),
    ("installed-deps", '\0'),
    ("installed-depend", '\0'),
    ("installed-rdepend", '\0'),
    ("installed-pdepend", '\0'),
    ("installed-bdepend", '\0'),
    ("installed-idepend", '\0'),
    ("set", '\0'),
    ("use", 'U'),
    ("installed-with-use", '\0'),
    ("installed-without-use", '\0'),
    ("not", '!'),
    ("or", 'o'),
    ("and", 'a'),
    ("open", '('),
    ("close", ')'),
];

/// The same for options with an optional argument
pub const ARG_OPTIONS: &[&str] = &[
    "multi-binary",
    "installed-from-overlay",
    "in-overlay",
    "only-in-overlay",
    "installed-in-overlay",
];

fn field_of(name: &str) -> Option<u32> {
    let depend = |name| {
        ["depend", "rdepend", "pdepend", "bdepend", "idepend"].iter().position(|d| *d == name)
    };
    if let Some(i) = name.strip_prefix("available-").and_then(depend) {
        return Some(field::AVAILABLE[i]);
    }
    if let Some(i) = name.strip_prefix("installed-").and_then(depend) {
        return Some(field::INSTALLED[i]);
    }
    if let Some(i) = depend(name) {
        return Some(field::AVAILABLE[i] | field::INSTALLED[i]);
    }
    Some(match name {
        "any" => field::ANY,
        "name" => field::NAME,
        "category" => field::CATEGORY,
        "category-name" => field::CATEGORY_NAME,
        "description" => field::DESCRIPTION,
        "license" => field::LICENSE,
        "homepage" => field::HOMEPAGE,
        "use" => field::IUSE,
        "deps" => field::DEPS,
        "available-deps" => field::DEPSA,
        "installed-deps" => field::DEPSI,
        "set" => field::SET,
        "src-uri" => field::SRC_URI,
        "eapi" => field::EAPI,
        "installed-eapi" => field::INST_EAPI,
        "slot" => field::SLOT,
        "fullslot" => field::FULLSLOT,
        "installed-slot" => field::INST_SLOT,
        "installed-fullslot" => field::INST_FULLSLOT,
        "installed-with-use" => field::USE_ENABLED,
        "installed-without-use" => field::USE_DISABLED,
        _ => return None,
    })
}

fn kind_of(name: &str) -> Option<Kind> {
    Some(match name {
        "regex" => Kind::Regex,
        "regex-case" => Kind::RegexCase,
        "exact" => Kind::Exact,
        "begin" => Kind::Begin,
        "end" => Kind::End,
        "substring" => Kind::Substring,
        "pattern" => Kind::Pattern,
        _ => return None,
    })
}

fn stability_of(name: &str) -> Option<u8> {
    Some(match name {
        "stable" => stable::FULL,
        "testing" => stable::TESTING,
        "non-masked" => stable::NONMASKED,
        "system" => stable::SYSTEM,
        "profile" => stable::PROFILE,
        _ => return None,
    })
}

fn obsolete(rc: &EixRc) -> Obsolete {
    let mut o = Obsolete::default();
    if rc.get_bool("TEST_FOR_REDUNDANCY") {
        for (name, flag) in [
            ("DOUBLE", red::DOUBLE),
            ("DOUBLE_LINE", red::DOUBLE_LINE),
            ("MIXED", red::MIXED),
            ("WEAKER", red::WEAKER),
            ("STRANGE", red::STRANGE),
            ("NO_CHANGE", red::NO_CHANGE),
            ("MASK_NO_CHANGE", red::MASK),
            ("UNMASK_NO_CHANGE", red::UNMASK),
            ("DOUBLE_MASKED", red::DOUBLE_MASK),
            ("DOUBLE_UNMASKED", red::DOUBLE_UNMASK),
            ("DOUBLE_USE", red::DOUBLE_USE),
            ("DOUBLE_ENV", red::DOUBLE_ENV),
            ("DOUBLE_LICENSE", red::DOUBLE_LICENSE),
            ("DOUBLE_RESTRICT", red::DOUBLE_RESTRICT),
            ("DOUBLE_CFLAGS", red::DOUBLE_CFLAGS),
            ("IN_KEYWORDS", red::IN_KEYWORDS),
            ("IN_MASK", red::IN_MASK),
            ("IN_UNMASK", red::IN_UNMASK),
            ("IN_USE", red::IN_USE),
            ("IN_ENV", red::IN_ENV),
            ("IN_LICENSE", red::IN_LICENSE),
            ("IN_RESTRICT", red::IN_RESTRICT),
            ("IN_CFLAGS", red::IN_CFLAGS),
        ] {
            rc.get_redundant_flags(&format!("REDUNDANT_IF_{name}"), flag, &mut o.red);
        }
    }
    if rc.get_bool("TEST_FOR_NONEXISTENT") {
        o.test_installed = ins::NONEXISTENT;
        if rc.get_bool("NONEXISTENT_IF_MASKED") {
            o.test_installed |= ins::MASKED;
        }
        if rc.get_bool("NONEXISTENT_IF_OTHER_OVERLAY") {
            o.test_installed |= ins::OVERLAY;
        }
    }
    o
}

/// Whether to read the pipe, and whether the input is assumed to be masks
type Pipe = Option<bool>;

/// Parse the arguments, name being the function to get the long name of an option
pub fn parse_cli(
    rc: &EixRc,
    ps: &PortageSettings,
    header: &DbHeader,
    args: &[Param],
    name: impl Fn(i32) -> &'static str,
) -> (MatchTree, Pipe) {
    let mut tree = MatchTree::new(rc.get_bool("DEFAULT_IS_OR"));
    let mut pipe: Pipe = None;
    // The current test and whether there is a current pipe
    let mut test: Option<PackageTest> = None;
    let mut curr_pipe = false;
    let overlays = |list: &mut Option<_>, name: &str| {
        let list = list.get_or_insert_default();
        header.get_overlays(list, name, Some(ps.get("PORTDIR")), OVTEST_ALL);
    };
    let finish = |test: &mut Option<PackageTest>, pipe: &mut bool, pattern: &str, tree: &mut MatchTree| {
        if test.is_some() || *pipe {
            let mut test = test.take();
            if let Some(t) = &mut test {
                t.finalize(rc, pattern);
            }
            tree.parse_test(test, std::mem::take(pipe));
        }
    };
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        let option = match arg {
            Param::Arg(pattern) => {
                test.get_or_insert_default();
                finish(&mut test, &mut curr_pipe, pattern, &mut tree);
                continue;
            }
            Param::Opt(n) => name(*n),
        };
        match option {
            "and" | "or" | "not" | "open" | "close" => {
                finish(&mut test, &mut curr_pipe, "", &mut tree);
                match option {
                    "and" => tree.parse_operator(true),
                    "or" => tree.parse_operator(false),
                    "not" => tree.parse_negate(),
                    "open" => tree.parse_open(),
                    _ => tree.parse_close(),
                }
                continue;
            }
            "pipe" | "pipe-mask" => {
                pipe = Some(pipe == Some(true) || option == "pipe-mask");
                curr_pipe = true;
                continue;
            }
            _ => {}
        }
        let t = test.get_or_insert_default();
        if let Some(f) = field_of(option) {
            t.field |= f;
            continue;
        }
        if let Some(kind) = kind_of(option) {
            t.kind = Some(kind);
            continue;
        }
        if let Some(bits) = stability_of(option.trim_end_matches(['+', '-'])) {
            let stability = match option.as_bytes().last() {
                Some(b'+') => &mut t.stability_local,
                Some(b'-') => &mut t.stability_nonlocal,
                _ => &mut t.stability_default,
            };
            *stability |= bits;
            continue;
        }
        if let Some(bits) = option.strip_prefix("installed-").and_then(|s| match s {
            "unstable" => Some(stable::FULL),
            "testing" => Some(stable::TESTING),
            "masked" => Some(stable::NONMASKED),
            _ => None,
        }) {
            t.instability |= bits;
            continue;
        }
        if let Some(name) = option.strip_prefix("restrict-") {
            t.restrictions |= RESTRICT.iter().find(|r| r.0 == name).map_or(0, |r| r.1);
            continue;
        }
        if let Some(name) = option.strip_prefix("properties-") {
            t.properties |= PROPERTIES.iter().find(|r| r.0 == name).map_or(0, |r| r.1);
            continue;
        }
        let mut next_arg = |numeric: bool| match iter.peek() {
            Some(Param::Arg(a)) if !numeric || is_numeric(a) => {
                iter.next();
                Some(a.as_str())
            }
            _ => None,
        };
        match option {
            "installed" => t.installed = true,
            "multi-installed" => (t.installed, t.multi_installed) = (true, true),
            "slotted" => t.slotted = true,
            "slots" => (t.slotted, t.multi_slot) = (true, true),
            "upgrade" => t.upgrade = Some(rc.get_local_mode("UPGRADE_LOCAL_MODE")),
            "upgrade+" => t.upgrade = Some(LocalMode::Local),
            "upgrade-" => t.upgrade = Some(LocalMode::NonLocal),
            "binary" => t.binarynum = 1,
            "multi-binary" => t.binarynum = next_arg(true).map_or(2, |n| u64::from(atou(n) as u16)),
            "world" => t.world = true,
            "world-file" => (t.world, t.world_only_file) = (true, true),
            "world-set" => t.worldset = true,
            "selected" => (t.world, t.world_only_selected) = (true, true),
            "selected-file" => {
                (t.world, t.world_only_selected, t.world_only_file) = (true, true, true);
            }
            "selected-set" => (t.worldset, t.worldset_only_selected) = (true, true),
            "in-overlay" => match next_arg(false) {
                Some(name) => overlays(&mut t.overlay_list, name),
                // This is a fallthrough in the original
                None => t.have_nonvirtual = true,
            },
            "nonvirtual" => t.have_nonvirtual = true,
            "virtual" => t.have_virtual = true,
            "overlay" => t.overlay = true,
            "only-in-overlay" => {
                overlays(&mut t.overlay_only_list, next_arg(false).unwrap_or_default());
            }
            "installed-in-overlay" => {
                overlays(&mut t.in_overlay_inst_list, next_arg(false).unwrap_or_default());
            }
            "installed-in-some-overlay" => overlays(&mut t.in_overlay_inst_list, ""),
            "installed-from-overlay" => {
                overlays(&mut t.from_overlay_inst_list, next_arg(false).unwrap_or_default());
            }
            "installed-overlay" => overlays(&mut t.from_overlay_inst_list, ""),
            "dup-packages" => t.dup_packages = Some(rc.get_bool("DUP_PACKAGES_ONLY_OVERLAYS")),
            "dup-versions" => t.dup_versions = Some(rc.get_bool("DUP_VERSIONS_ONLY_OVERLAYS")),
            "test-obsolete" => t.obsolete = Some(obsolete(rc)),
            "fuzzy" => {
                let max = next_arg(true).map(|n| Kind::Fuzzy(atou(n) as usize));
                t.kind = Some(max.unwrap_or_else(|| default_fuzzy(rc)));
            }
            _ => unreachable!("unhandled option {option}"),
        }
    }
    finish(&mut test, &mut curr_pipe, "", &mut tree);
    tree.end_parse();
    (tree, pipe)
}

/// Whether a word of the output of emerge might be a package
fn is_package_word(word: &str) -> bool {
    let Some(i) = word.find('/').filter(|i| *i != 0 && i + 1 != word.len()) else {
        return false;
    };
    let rest = &word[i + 1..];
    let Some(j) = rest.find('/') else {
        return true;
    };
    // A second / is only allowed in the slot
    !rest[j + 1..].contains('/')
        && match rest.find(':') {
            Some(colon) if colon < j => rest[colon + 1..].find(':').is_none_or(|c| colon + 1 + c > j),
            _ => false,
        }
}

/// Read the output of emerge or masks from stdin
pub fn read_pipe(masks: bool) -> Option<MaskList> {
    let kind = if masks { MaskType::Mark } else { MaskType::MarkOptional };
    let mut list = None;
    for line in std::io::stdin().lock().split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        for word in words(&line).filter(|w| is_package_word(w)) {
            let mut m = Mask::new(kind);
            if m.parse(word, &mut String::new(), -1, None) != Parsed::Error {
                list.get_or_insert_with(MaskList::default).add(m);
            }
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_words() {
        for w in ["a/b", "a/b:1/2", "=a/b-1:0/3::r"] {
            assert!(is_package_word(w), "{w}");
        }
        for w in ["a", "/b", "a/", "a/b/c", "a/b:1/2/3", "a/b::c/d", "http://a/b"] {
            assert!(!is_package_word(w), "{w}");
        }
    }
}
