//! Output in XML format

use crate::eixrc::EixRc;
use crate::output::installed_indices;
use crate::output::print::{Context, PrintFormat};
use crate::portage::package::Package;
use crate::portage::version::{PROPERTIES, RESTRICT, USE_DEPEND, USE_REQUIRED_USE, key, mask};
use crate::say;
use crate::tk::files::date_conv;
use crate::tk::fmt::out;
use crate::tk::strutil::join;
use std::sync::atomic::Ordering::Relaxed;

const CURRENT: u32 = 16;

pub struct PrintXml {
    category: String,
    print_overlay: bool,
    /// Which keywords to print, and whether to omit the second if they agree
    keywords: (bool, bool, bool),
    prefer_effective: bool,
    date: String,
}

pub fn escape(quoted: bool, s: &str) -> String {
    let mut ret = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => ret.push_str("&amp;"),
            '<' => ret.push_str("&lt;"),
            '>' => ret.push_str("&gt;"),
            '\'' if quoted => ret.push_str("&apos;"),
            '"' if quoted => ret.push_str("&quot;"),
            c => ret.push(c),
        }
    }
    ret
}

pub fn element(prefix: &str, name: &str, content: &str) {
    if content.is_empty() {
        say!("%s<%s/>", prefix, name);
    } else {
        say!("%s<%s>%s</%2$s>", prefix, name, escape(false, content));
    }
}

fn key_name(key: u8) -> &'static str {
    [
        (key::ARCHUNSTABLE, "keyword"),
        (key::MINUSKEYWORD, "minus_keyword"),
        (key::ALIENSTABLE, "alien_stable"),
        (key::ALIENUNSTABLE, "alien_unstable"),
        (key::MINUSUNSTABLE, "minus_unstable"),
        (key::MINUSASTERISK, "minus_asterisk"),
    ]
    .iter()
    .find(|k| key & k.0 != 0)
    .map_or("missing_keyword", |k| k.1)
}

/// The reasons for being masked and unmasked; was is the state without local settings.
fn mask_texts(
    (mask, key): (u8, u8),
    (was_mask, was_key): (u8, u8),
) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut masks, mut unmasks) = (Vec::new(), Vec::new());
    if was_mask & mask::HARD != 0 {
        let masked = mask & mask::HARD != 0;
        let profile = if masked { mask } else { was_mask } & mask::PROFILE != 0;
        masks.push(if profile { "profile" } else { "hard" });
        if !masked {
            unmasks.push("package_unmask");
        }
    } else if mask & mask::HARD != 0 {
        masks.push("package_mask");
    }
    if key & key::STABLE == 0 {
        masks.push(key_name(key));
    } else if was_key & key::STABLE == 0 {
        masks.push(key_name(was_key));
        unmasks.push("package_keywords");
    }
    (masks, unmasks)
}

fn print_iuse(iuse: &[(&str, u8)], wanted: u8, default: &str) {
    let names = iuse.iter().filter(|i| i.1 & wanted != 0).map(|i| i.0);
    let names = join(names, " ");
    if !names.is_empty() {
        say!("\t\t\t\t<iuse%s>%s</iuse>", default, escape(false, &names));
    }
}

impl PrintXml {
    pub fn start(rc: &EixRc) -> Self {
        out(&format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<eixdump version=\"{CURRENT}\">\n"
        ));
        let values = ["none", "both", "effective*", "effective", "full*", "full"];
        // The full keywords, the effective keywords, and whether only one of them if they agree
        let keywords = match rc.get_bool_text("XML_KEYWORDS", &values) {
            0 | -1 => (false, false, false),
            -2 => (true, true, false),
            -3 | -5 => (true, true, true),
            -4 => (false, true, false),
            _ => (true, false, false),
        };
        PrintXml {
            category: String::new(),
            print_overlay: rc.get_bool("XML_OVERLAY"),
            keywords,
            prefer_effective: rc.get_bool_text("XML_KEYWORDS", &values) == -3,
            date: rc.get("XML_DATE"),
        }
    }

    pub fn finish(&self) {
        if !self.category.is_empty() {
            out("\t</category>\n");
        }
        out("</eixdump>\n");
    }

    pub fn package(&mut self, c: &Context, format: &PrintFormat, p: &mut Package) {
        if self.category != p.category {
            if !self.category.is_empty() {
                out("\t</category>\n");
            }
            self.category.clone_from(&p.category);
            say!("\t<category name=\"%s\">", escape(true, &p.category));
        }
        say!("\t\t<package name=\"%s\">", escape(true, &p.name));
        element("\t\t\t", "description", &p.desc);
        element("\t\t\t", "homepage", &p.homepage);
        element("\t\t\t", "licenses", &p.licenses);
        let installed = c.vardb.installed(p);
        for (i, inst) in installed_indices(c, p).into_iter().enumerate() {
            let inst = inst.map(|i| &installed[i]);
            let was = c.stability.calc_version_flags(false, p, i);
            let v = &p.versions[i];
            let mut attributes = String::new();
            let mut attribute = |name: &str, value: &str| {
                if !value.is_empty() {
                    attributes.push_str(&format!(" {name}=\"{}\"", escape(true, value)));
                }
            };
            if v.overlay_key != 0 {
                if format.is_virtual(v.overlay_key) {
                    attribute("virtual", "1");
                }
                let overlay = c.header.overlay(v.overlay_key);
                if self.print_overlay || overlay.label().is_empty() {
                    attribute("overlay", overlay.path());
                }
                attribute("repository", overlay.label());
            }
            if !v.short_fullslot().is_empty() {
                attribute("slot", &v.long_fullslot());
            }
            attribute("srcURI", &v.src_uri);
            if let Some(inst) = inst {
                let date = date_conv(&self.date, c.vardb.read_date(p, inst));
                attributes.push_str(&format!(
                    " installed=\"1\" installDate=\"{}\" installEAPI=\"{}\"",
                    escape(true, &date),
                    escape(true, c.vardb.read_eapi(p, inst))
                ));
            }
            say!(
                "\t\t\t<version id=\"%s\" EAPI=\"%s\"%s>",
                escape(true, &v.full()),
                escape(true, &v.eapi),
                attributes
            );
            let (masks, unmasks) = mask_texts((v.maskflags, v.keyflags), was);
            for m in masks {
                say!("\t\t\t\t<mask type=\"%s\"/>", m);
            }
            for r in v.reasons.iter().filter(|r| !r.is_empty()) {
                let lines = r.iter().map(|l| escape(false, l));
                say!("\t\t\t\t<maskreason>%s\n</maskreason>", join(lines, "\n\n"));
            }
            for m in unmasks {
                say!("\t\t\t\t<unmask type=\"%s\"/>", m);
            }
            let iuse = v.iuse.natural();
            print_iuse(&iuse, 1, "");
            print_iuse(&iuse, 2, " default=\"1\"");
            print_iuse(&iuse, 4, " default=\"-1\"");
            let optional = |name: &str, content: &str| {
                if !content.is_empty() {
                    element("\t\t\t\t", name, content);
                }
            };
            if USE_REQUIRED_USE.load(Relaxed) {
                optional("required_use", &v.required_use);
            }
            if let Some(inst) = inst {
                let u = c.vardb.read_use(p, inst);
                for (enabled, attribute) in [(false, "0"), (true, "1")] {
                    let flags = join(u.iuse.iter().filter(|f| u.used.contains(*f) == enabled), " ");
                    if !flags.is_empty() {
                        let flags = escape(false, &flags);
                        say!("\t\t\t\t<use enabled=\"%s\">%s</use>", attribute, flags);
                    }
                }
            }
            for name in crate::output::RESTRICT_ORDER {
                if RESTRICT.iter().any(|r| r.0 == name && r.1 & v.restrict != 0) {
                    say!("\t\t\t\t<restrict flag=\"%s\"/>", name);
                }
            }
            for (name, _) in PROPERTIES.iter().filter(|r| r.1 & v.properties != 0) {
                say!("\t\t\t\t<properties flag=\"%s\"/>", name);
            }
            let (full, effective) = (&v.full_keywords, v.effective_keywords());
            let (mut print_full, mut print_effective, only_one) = self.keywords;
            if only_one && full == effective {
                (print_full, print_effective) = (!self.prefer_effective, self.prefer_effective);
            }
            if print_full {
                element("\t\t\t\t", "keywords", full);
            }
            if print_effective {
                element("\t\t\t\t", "effective_keywords", effective);
            }
            if USE_DEPEND.load(Relaxed) {
                for (i, name) in ["depend", "rdepend", "pdepend", "bdepend", "idepend"].iter().enumerate() {
                    optional(name, &v.depend.get(i, false));
                }
            }
            out("\t\t\t</version>\n");
        }
        out("\t\t</package>\n");
    }
}
