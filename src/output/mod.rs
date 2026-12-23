pub mod parser;
pub mod print;
pub mod proto;
pub mod xml;

use crate::portage::package::Package;
use crate::portage::version::BasicVersion;
use std::cmp::Ordering::Equal;

/// The order in which restrictions are output in the XML and protobuf format
const RESTRICT_ORDER: [&str; 10] = [
    "binchecks",
    "strip",
    "test",
    "userpriv",
    "installsources",
    "fetch",
    "mirror",
    "primaryuri",
    "bindist",
    "parallel",
];

/// For each version of p the index of the corresponding installed version.
/// If the overlay is not clear, only the last of equal versions is considered as installed.
fn installed_indices(c: &print::Context, p: &Package) -> Vec<Option<usize>> {
    let installed = c.vardb.installed(p);
    let mut ret = vec![None; p.versions.len()];
    if installed.is_empty() {
        return ret;
    }
    let find = |v: &BasicVersion| installed.iter().position(|i| i.cmp_basic(v) == Equal);
    let mut known: Vec<&BasicVersion> = Vec::new();
    for (v, r) in p.versions.iter().zip(&mut ret) {
        if c.vardb.is_installed_version(p, v, c.header) > 0 {
            known.push(v);
            *r = find(v);
        }
    }
    for (v, r) in p.versions.iter().zip(&mut ret).rev() {
        if !known.iter().any(|k| k.cmp_basic(v) == Equal) {
            known.push(v);
            *r = find(v);
        }
    }
    ret
}
