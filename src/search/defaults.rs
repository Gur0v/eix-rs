//! The default match field and algorithm for a pattern

use crate::die;
use crate::eixrc::EixRc;
use crate::say_error;
use crate::search::algorithm::Kind;
use crate::search::packagetest::field::*;
use crate::tk::fmt::tr;
use crate::tk::regex::Regex;
use crate::tk::strutil::split_escaped;
use std::cell::OnceCell;

/// The fields for |, &, and !, the pattern, and None for the algorithm "error"
type AlgorithmRule = ([u32; 3], Regex, Option<Kind>);

thread_local! {
    // The variables are parsed only once so that errors are not repeated.
    static FIELDS: OnceCell<Vec<(Regex, u32)>> = const { OnceCell::new() };
    static ALGORITHMS: OnceCell<Vec<AlgorithmRule>> = const { OnceCell::new() };
}

/// The name in lowercase if it is completely in uppercase or lowercase
fn lowercase(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    if s == lower || s == s.to_ascii_uppercase() { lower } else { String::new() }
}

fn name2field(name: &str, for_field: bool) -> u32 {
    let field = match lowercase(name).replace('-', "_").as_str() {
        "name" => NAME,
        "description" => DESCRIPTION,
        "license" => LICENSE,
        "category" => CATEGORY,
        "category_name" | "category/name" => CATEGORY_NAME,
        "homepage" => HOMEPAGE,
        "iuse" | "use" => IUSE,
        "with_use" | "installed_with_use" => USE_ENABLED,
        "without_use" | "installed_without_use" => USE_DISABLED,
        "set" => SET,
        "src_uri" | "srcuri" => SRC_URI,
        "eapi" => EAPI,
        "installed_eapi" | "installedeapi" | "instelledeapi" => INST_EAPI,
        "slot" => SLOT,
        "fullslot" => FULLSLOT,
        "installed_slot" | "installedslot" => INST_SLOT,
        "installed_fullslot" | "installedfullslot" => INST_FULLSLOT,
        "dep" | "deps" | "dependencies" => DEPS,
        "depend" => DEPEND,
        "rdepend" => RDEPEND,
        "pdepend" => PDEPEND,
        "bdepend" => BDEPEND,
        "idepend" => IDEPEND,
        "error" => NONE,
        _ if for_field => {
            say_error!(tr("unknown match field \"%s\" in DEFAULT_MATCH_FIELD"), name);
            return NAME;
        }
        _ => {
            say_error!(tr("unknown match field \"%s\" in DEFAULT_MATCH_ALGORITHM"), name);
            return NONE;
        }
    };
    if !for_field && field == NONE {
        say_error!(tr("match field \"error\" is invalid in DEFAULT_MATCH_ALGORITHM"));
    }
    field
}

/// Return None for the algorithm "error"
fn name2algorithm(rc: &EixRc, name: &str) -> Option<Kind> {
    Some(match lowercase(name).as_str() {
        "regex" | "regexp" => Kind::Regex,
        "regexcase" | "regexpcase" => Kind::RegexCase,
        "exact" => Kind::Exact,
        "begin" => Kind::Begin,
        "end" => Kind::End,
        "substring" => Kind::Substring,
        "pattern" => Kind::Pattern,
        "fuzzy" => default_fuzzy(rc),
        "error" => return None,
        _ => {
            say_error!(tr("unknown match algorithm \"%s\" in DEFAULT_MATCH_ALGORITHM"), name);
            Kind::Regex
        }
    })
}

pub fn default_fuzzy(rc: &EixRc) -> Kind {
    Kind::Fuzzy(rc.get_integer("LEVENSHTEIN_DISTANCE") as usize)
}

fn parse_fields(rc: &EixRc) -> Vec<(Regex, u32)> {
    split_escaped(&rc.get("DEFAULT_MATCH_FIELD"))
        .chunks(2)
        .map(|pair| {
            let (regex, name) = if let [r, n] = pair { (r.as_str(), n) } else { ("", &pair[0]) };
            (Regex::new(regex, 0), name2field(name, true))
        })
        .collect()
}

pub fn default_field(rc: &EixRc, pattern: &str) -> u32 {
    let field = FIELDS.with(|f| {
        let fields = f.get_or_init(|| parse_fields(rc));
        fields.iter().find(|f| f.0.is_match(pattern)).map_or(NAME, |f| f.1)
    });
    if field == NONE {
        die!(
            tr("cannot autodetect match field for search string \"%s\"\n\
                Specify some explicitly, e.g. --any, --name, --category, --slot, etc."),
            pattern
        );
    }
    field
}

/// Parse a specification like "|name&slot!use" to the fields for |, &, and !
fn field_specification(spec: &str) -> [u32; 3] {
    let mut fields = [NONE; 3];
    let mut rest = spec;
    while let Some(c) = rest.chars().next() {
        let Some(i) = "|&!".find(c) else {
            say_error!(tr("missing '|', '&', or '!' in \"%s\" in DEFAULT_MATCH_ALGORITHM"), spec);
            break;
        };
        let end = rest[1..].find(['|', '&', '!']).map_or(rest.len(), |e| e + 1);
        fields[i] |= name2field(&rest[1..end], false);
        rest = &rest[end..];
    }
    fields
}

fn parse_algorithm(rc: &EixRc, pair: &[String]) -> AlgorithmRule {
    let [expression, name] = pair else {
        return ([NONE; 3], Regex::new("", 0), name2algorithm(rc, &pair[0]));
    };
    let mut regex = expression.as_str();
    let mut fields = [NONE; 3];
    if let Some(rest) = expression.strip_prefix('(') {
        if let Some((s, r)) = rest.split_once(')') {
            regex = r;
            fields = field_specification(s);
        } else {
            let msg = tr("closing ')' missing in \"%s\" in DEFAULT_MATCH_ALGORITHM");
            say_error!(msg, expression);
        }
    }
    (fields, Regex::new(regex, 0), name2algorithm(rc, name))
}

pub fn default_algorithm(rc: &EixRc, pattern: &str, field: u32) -> Kind {
    let matches = |([or, and, not], regex, _): &&AlgorithmRule| {
        (*or == NONE || or & field != NONE)
            && and & field == *and
            && (*not == NONE || field & !not == NONE)
            && regex.is_match(pattern)
    };
    let found = ALGORITHMS.with(|a| {
        let rules = a.get_or_init(|| {
            let spec = split_escaped(&rc.get("DEFAULT_MATCH_ALGORITHM"));
            spec.chunks(2).map(|pair| parse_algorithm(rc, pair)).collect()
        });
        rules.iter().find(matches).map_or(Some(Kind::Regex), |r| r.2)
    });
    let Some(algorithm) = found else {
        die!(
            tr("cannot autodetect match algorithm for search string \"%s\"\n\
                Specify some explicitly, e.g. --regex, --pattern, --exact, etc."),
            pattern
        );
    };
    algorithm
}
