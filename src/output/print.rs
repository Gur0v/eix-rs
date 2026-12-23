//! Printing packages according to a format

use crate::db::DbHeader;
use crate::die;
use crate::eixrc::{EixRc, LocalMode};
use crate::output::parser::{Condition, Node, Rhs, parse_colors, parse_format};
use crate::portage::mask_list::MaskList;
use crate::portage::overlay::OverlayIdent;
use crate::portage::package::Package;
use crate::portage::settings::PortageSettings;
use crate::portage::stability::SetStability;
use crate::portage::vardb::{InstVersion, VarDbPkg};
use crate::portage::version::{
    BasicVersion, BinPkg, IUseSet, PROPERTIES, RESTRICT, USE_REQUIRED_USE, Version, full_slot,
    iuse_prefix, key, long_slot, mask,
};
use crate::say_error;
use crate::tk::color::{COLORSCHEME, parse_color};
use crate::tk::files::{date_conv, is_virtual};
use crate::tk::fmt::tr;
use crate::tk::outstr::OutputString;
use crate::tk::regex::{Regex, RegexList};
use crate::tk::strutil::{atou, join, split, split_escaped};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The column in which the last output ended
static CURRCOLUMN: AtomicUsize = AtomicUsize::new(0);

/// What is printed
pub enum Entity<'a> {
    Package(&'a mut Package),
    /// The old and the new package
    Diff(&'a mut Package, &'a mut Package),
}

/// The data needed to calculate the properties
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub header: &'a DbHeader,
    pub vardb: &'a VarDbPkg,
    pub ps: &'a PortageSettings,
    pub stability: &'a SetStability<'a>,
}

#[derive(Clone, Copy, PartialEq)]
enum Expand {
    No,
    Yes,
    Omit,
}

/// The version within a loop
enum Ver {
    /// An index of package.versions
    Available(usize),
    Installed(Rc<Vec<InstVersion>>, usize),
}

/// The version for which properties are calculated and its position within the loop
struct VersionVariables {
    version: Ver,
    first: bool,
    last: bool,
    slotfirst: bool,
    slotlast: bool,
    oneslot: bool,
}

impl VersionVariables {
    fn new(version: Ver) -> Self {
        VersionVariables {
            version,
            first: true,
            last: true,
            slotfirst: true,
            slotlast: true,
            oneslot: true,
        }
    }
}

#[derive(Clone)]
struct Cached {
    nodes: Rc<Vec<Node>>,
    /// Whether we currently print it: This is used to avoid recursion
    in_use: bool,
}

#[derive(Clone)]
pub struct PrintFormat<'a> {
    rc: &'a EixRc,
    pub no_color: bool,
    /// Shall we show versions linewise?
    pub style_version_lines: bool,
    pub slot_sorted: bool,
    /// Print use in alphabetical order (not by set/unset)
    pub alpha_use: bool,
    pub recommend_mode: LocalMode,
    pub color_overlaykey: String,
    pub color_virtualkey: String,
    pub color_keyend: String,
    pub color_overlayname: String,
    pub color_overlaynameend: String,
    pub color_numbertext: String,
    pub color_numbertextend: String,
    pub color_end: String,
    /// The strings before the variable, before the values, and after the values
    expand_use: [OutputString; 3],
    expand_iuse: [OutputString; 3],
    expand_coll: [OutputString; 3],
    set_use: [OutputString; 2],
    unset_use: [OutputString; 2],
    /// The strings between lines and between reasons
    maskreasons: [OutputString; 2],
    maskreasonss: [OutputString; 2],
    virtuals: Vec<bool>,
    /// If set, overlays are renumbered in the order of their usage
    pub overlay_translations: RefCell<Option<Vec<usize>>>,
    /// If nonempty, note the used overlays (without the main repository)
    pub overlay_used: RefCell<Vec<bool>>,
    pub marked_list: Option<Rc<MaskList>>,
    cache: RefCell<HashMap<String, Cached>>,
    variables: RefCell<HashMap<String, OutputString>>,
}

fn flag(b: bool) -> OutputString {
    if b { OutputString::one() } else { OutputString::default() }
}

fn number(n: impl ToString) -> OutputString {
    let s = n.to_string();
    OutputString::with_size(&s, s.len())
}

fn append_space(s: &mut OutputString) {
    if !s.is_empty() {
        s.append_sized(" ", 1);
    }
}

fn parse_termdark(termdark: &str) -> (Vec<String>, Vec<(bool, bool)>) {
    let terms = split_escaped(termdark);
    let (mut regexp, mut modes) = (Vec::new(), Vec::new());
    for pair in terms.chunks(2) {
        let mode = match pair[pair.len() - 1].as_str() {
            "true" => (true, false),
            "true*" => (true, true),
            "false" => (false, false),
            "false*" => (false, true),
            _ => die!(tr("DARK_TERM has illegal format: %s"), termdark),
        };
        modes.push(mode);
        if pair.len() == 1 {
            return (regexp, modes);
        }
        regexp.push(pair[0].clone());
    }
    modes.push((true, true));
    (regexp, modes)
}

fn is_dark(rc: &EixRc, term: &str) -> bool {
    let dark = rc.get_bool_text("DARK", &["auto"]);
    if dark >= 0 {
        return dark != 0;
    }
    let (regexp, modes) = parse_termdark(&rc.get("TERM_DARK"));
    let matches = |r: &String| Regex::new(r, 0).is_match(term);
    let i = regexp.iter().position(matches).unwrap_or(regexp.len());
    let (dark, check) = modes[i];
    let colorfgbg = rc.get("COLORFGBG");
    if check && !colorfgbg.is_empty() {
        return RegexList::new(&rc.get("COLORFGBG_DARK")).is_match(&colorfgbg);
    }
    dark
}

fn set_colorscheme(rc: &EixRc) {
    let term = rc.get("TERM");
    let matches = |i: &u8| RegexList::new(&rc.get(&format!("TERM_ALT{i}"))).is_match(&term);
    let scheme = [3, 2, 1].into_iter().find(matches).unwrap_or(0);
    let schemes = split(&rc.get(&format!("COLORSCHEME{scheme}")));
    if let Some(first) = schemes.first() {
        let light = schemes.get(1).filter(|_| !is_dark(rc, &term));
        COLORSCHEME.store(atou(light.unwrap_or(first)) as usize, Relaxed);
    }
}

impl<'a> PrintFormat<'a> {
    pub fn new(rc: &'a EixRc) -> Self {
        set_colorscheme(rc);
        PrintFormat {
            rc,
            no_color: false,
            style_version_lines: false,
            slot_sorted: false,
            alpha_use: rc.get_bool("SORT_INST_USE_ALPHA"),
            recommend_mode: LocalMode::Default,
            color_overlaykey: String::new(),
            color_virtualkey: String::new(),
            color_keyend: String::new(),
            color_overlayname: String::new(),
            color_overlaynameend: String::new(),
            color_numbertext: String::new(),
            color_numbertextend: String::new(),
            color_end: String::new(),
            expand_use: Default::default(),
            expand_iuse: Default::default(),
            expand_coll: Default::default(),
            set_use: Default::default(),
            unset_use: Default::default(),
            maskreasons: Default::default(),
            maskreasonss: Default::default(),
            virtuals: Vec::new(),
            overlay_translations: RefCell::default(),
            overlay_used: RefCell::default(),
            marked_list: None,
            cache: RefCell::default(),
            variables: RefCell::default(),
        }
    }

    /// Set all colors according to no_color
    pub fn setup_colors(&mut self) {
        let (rc, no_color) = (self.rc, self.no_color);
        let color = |s: String| {
            if no_color {
                return String::new();
            }
            parse_color(&s).unwrap_or_else(|e| {
                say_error!("%s", e);
                s
            })
        };
        self.color_overlaykey = color(rc.get("COLOR_OVERLAYKEY"));
        self.color_virtualkey = color(rc.get("COLOR_VIRTUALKEY"));
        self.color_keyend = color(rc.get("COLOR_KEYEND"));
        self.color_overlayname = color(rc.get("COLOR_OVERLAYNAME"));
        self.color_overlaynameend = color(rc.get("COLOR_OVERLAYNAMEEND"));
        self.color_numbertext = color(rc.get("COLOR_NUMBERTEXT"));
        self.color_numbertextend = color(rc.get("COLOR_NUMBERTEXTEND"));
        self.color_end = color(String::new());
        let text = |key: String| {
            let s = rc.get(&key);
            parse_colors(&s, !no_color).unwrap_or_else(|e| {
                say_error!("%s", e);
                s.as_str().into()
            })
        };
        let expand = |name: &str| {
            [("BEFORE", "_START"), ("BEFORE", "_END"), ("AFTER", "")]
                .map(|(pos, end)| text(format!("FORMAT_{pos}_{name}_EXPAND{end}")))
        };
        self.expand_use = expand("USE");
        self.expand_iuse = expand("IUSE");
        self.expand_coll = expand("COLL");
        let around = |name: &str| ["BEFORE", "AFTER"].map(|p| text(format!("FORMAT_{p}_{name}")));
        self.set_use = around("SET_USE");
        self.unset_use = around("UNSET_USE");
        let reasons = |name: &str| ["LINESKIP", "SEP"].map(|p| text(format!("FORMAT_{name}_{p}")));
        self.maskreasons = reasons("MASKREASONS");
        self.maskreasonss = reasons("MASKREASONSS");
    }

    pub fn parse_format(&self, format: &str) -> Result<Vec<Node>, String> {
        parse_format(format, !self.no_color, false)
    }

    /// Find out which overlays are virtual
    pub fn set_virtuals(&mut self, header: &DbHeader) {
        let prefix = self.rc.get("EPREFIX_VIRTUAL");
        let is_virtual = |o: &OverlayIdent| is_virtual(&format!("{prefix}{}", o.path()));
        self.virtuals = header.overlays.iter().skip(1).map(is_virtual).collect();
    }

    pub fn is_virtual(&self, overlay: usize) -> bool {
        overlay != 0 && self.virtuals.get(overlay - 1) == Some(&true)
    }

    pub fn have_virtual(&self, p: &Package, nonvirtual: bool) -> bool {
        p.versions.iter().any(|v| self.is_virtual(v.overlay_key) != nonvirtual)
    }

    pub fn overlay_keytext(&self, overlay: usize, plain: bool) -> OutputString {
        let mut num = overlay;
        if overlay != 0 {
            if let Some(used) = self.overlay_used.borrow_mut().get_mut(overlay - 1) {
                *used = true;
            }
            if let Some(translations) = self.overlay_translations.borrow_mut().as_mut() {
                num = translations[overlay - 1];
                if num == 0 {
                    num = translations.iter().max().unwrap_or(&0) + 1;
                    translations[overlay - 1] = num;
                }
            }
        }
        if plain { number(num) } else { self.bracketed(self.is_virtual(overlay), &num.to_string()) }
    }

    fn bracketed(&self, virt: bool, s: &str) -> OutputString {
        let color = if virt { &self.color_virtualkey } else { &self.color_overlaykey };
        OutputString::with_size(&format!("{color}[{s}]{}", self.color_keyend), s.len() + 2)
    }

    /// Print the package; return true if something was actually printed.
    pub fn print(
        &self,
        context: &Context,
        root: &[Node],
        mut entity: Entity,
        check_only: bool,
    ) -> bool {
        self.cache.borrow_mut().values_mut().for_each(|c| c.in_use = false);
        self.variables.borrow_mut().clear();
        let printer = Printer { fmt: self, context: *context };
        let mut dummy = OutputString::default();
        printer.nodes(check_only.then_some(&mut dummy), &mut entity, None, root)
    }
}

struct Printer<'a> {
    fmt: &'a PrintFormat<'a>,
    context: Context<'a>,
}

impl Printer<'_> {
    /// Append the output to result or print it; return true if there was output.
    fn nodes(
        &self,
        mut result: Option<&mut OutputString>,
        entity: &mut Entity,
        vars: Option<&VersionVariables>,
        nodes: &[Node],
    ) -> bool {
        let variable = |name: &String| {
            self.fmt.variables.borrow().get(name).cloned().unwrap_or_default()
        };
        let mut printed = false;
        for node in nodes {
            let calculated;
            let s = match node {
                Node::Text(t) => t,
                Node::Variable(name) => {
                    calculated = variable(name);
                    &calculated
                }
                Node::Property(name) => {
                    calculated = self.property(entity, vars, name);
                    &calculated
                }
                Node::Set { name, negation, rhs } => {
                    let mut value = match rhs {
                        Rhs::Text(t) => t.clone(),
                        Rhs::Property(name) => self.property(entity, vars, name),
                        Rhs::Variable(name) => variable(name),
                    };
                    if *negation {
                        value = flag(value.is_empty());
                    }
                    self.fmt.variables.borrow_mut().insert(name.clone(), value);
                    continue;
                }
                Node::If(Condition { name, user_variable, negation, rhs, if_true, if_false, .. }) => {
                    let calculated;
                    let right = match rhs {
                        Rhs::Text(t) => t,
                        Rhs::Property(name) => {
                            calculated = self.property(entity, vars, name);
                            &calculated
                        }
                        Rhs::Variable(name) => {
                            calculated = variable(name);
                            &calculated
                        }
                    };
                    let left = if *user_variable {
                        variable(name)
                    } else {
                        self.property(entity, vars, name)
                    };
                    let ok = right.is_equal(&left) != *negation;
                    let nodes = if ok { if_true.as_deref().unwrap_or(&[]) } else { if_false };
                    printed |= self.nodes(result.as_deref_mut(), entity, vars, nodes);
                    continue;
                }
            };
            if s.is_empty() {
                continue;
            }
            printed = true;
            match &mut result {
                Some(r) => r.append(s),
                None => {
                    let mut column = CURRCOLUMN.load(Relaxed);
                    s.print(&mut column);
                    CURRCOLUMN.store(column, Relaxed);
                }
            }
        }
        printed
    }

    fn property(
        &self,
        entity: &mut Entity,
        vars: Option<&VersionVariables>,
        name: &str,
    ) -> OutputString {
        match entity {
            Entity::Package(p) => self.package_property(p, vars, name),
            Entity::Diff(old, new) => {
                if let Some(result) = self.diff_property(old, new, name) {
                    return flag(result);
                }
                if let Some(name) = name.strip_prefix("old") {
                    self.package_property(old, vars, name)
                } else {
                    self.package_property(new, vars, name.strip_prefix("new").unwrap_or(name))
                }
            }
        }
    }

    fn diff_property(&self, old: &mut Package, new: &mut Package, name: &str) -> Option<bool> {
        let test: fn(&Package, &Package) -> bool = match name {
            "better" => |old, new| new.have_worse(old, true),
            "bestbetter" => |old, new| new.have_worse(old, false),
            "worse" => |old, new| old.have_worse(new, true),
            "bestworse" => |old, new| old.have_worse(new, false),
            "differ" => |old, new| new.differ(old, true),
            "bestdiffer" => |old, new| new.differ(old, false),
            _ => return None,
        };
        Some(self.with_recommend_mode(new, |new| {
            self.with_recommend_mode(old, |old| test(old, new))
        }))
    }

    /// Calculate test with the stability according to recommend_mode
    fn with_recommend_mode(&self, p: &mut Package, test: impl FnOnce(&Package) -> bool) -> bool {
        if self.fmt.recommend_mode == LocalMode::Default {
            return test(p);
        }
        let saved = p.save_flags();
        let local = self.fmt.recommend_mode == LocalMode::Local;
        self.context.stability.set_stability_for(local, p);
        let result = test(p);
        p.restore_flags(&saved);
        result
    }

    /// Print a loop over the variable whose name is varname.
    fn print_loop(
        &self,
        varname: &str,
        p: &mut Package,
        body: impl FnOnce(&mut dyn FnMut(&VersionVariables, &mut Package), &mut Package),
    ) -> OutputString {
        let mut result = OutputString::default();
        let nodes = self.parse_variable(varname);
        body(
            &mut |vars, p| {
                self.nodes(Some(&mut result), &mut Entity::Package(p), Some(vars), &nodes);
            },
            p,
        );
        if let Some(c) = self.fmt.cache.borrow_mut().get_mut(varname) {
            c.in_use = false;
        }
        result
    }

    fn parse_variable(&self, varname: &str) -> Rc<Vec<Node>> {
        let mut cache = self.fmt.cache.borrow_mut();
        if let Some(c) = cache.get_mut(varname) {
            if c.in_use {
                die!(tr("variable %s calls itself for printing"), varname);
            }
            c.in_use = true;
            return c.nodes.clone();
        }
        let nodes = match self.fmt.parse_format(&self.fmt.rc.get(varname)) {
            Ok(nodes) => Rc::new(nodes),
            Err(e) => die!("%s", e),
        };
        cache.insert(varname.to_string(), Cached { nodes: nodes.clone(), in_use: true });
        nodes
    }

    fn versorted(&self, varname: &str, p: &mut Package, versions: &[usize]) -> OutputString {
        self.print_loop(varname, p, |print, p| {
            for (i, v) in versions.iter().enumerate() {
                let mut vars = VersionVariables::new(Ver::Available(*v));
                vars.first = i == 0;
                vars.slotfirst = vars.first;
                vars.last = i + 1 == versions.len();
                vars.slotlast = vars.last;
                print(&vars, p);
            }
        })
    }

    fn slotsorted(&self, varname: &str, p: &mut Package, versions: &[usize]) -> OutputString {
        let mut slots: Vec<Vec<usize>> = p.slotlist().iter().map(|s| s.1.clone()).collect();
        slots.iter_mut().for_each(|s| s.retain(|v| versions.contains(v)));
        let count = slots.iter().filter(|s| !s.is_empty()).count();
        // As in the original, slots without matching versions are counted here, too.
        slots.truncate(count);
        slots.retain(|s| !s.is_empty());
        self.print_loop(varname, p, |print, p| {
            for (i, slot) in slots.iter().enumerate() {
                for (j, v) in slot.iter().enumerate() {
                    let mut vars = VersionVariables::new(Ver::Available(*v));
                    vars.oneslot = count == 1;
                    vars.slotfirst = j == 0;
                    vars.slotlast = j + 1 == slot.len();
                    vars.first = i == 0 && vars.slotfirst;
                    vars.last = i + 1 == slots.len() && vars.slotlast;
                    print(&vars, p);
                }
            }
        })
    }

    fn installed(&self, varname: &str, p: &mut Package) -> OutputString {
        let ins = self.context.vardb.installed(p);
        self.print_loop(varname, p, |print, p| {
            for i in 0..ins.len() {
                let mut vars = VersionVariables::new(Ver::Installed(ins.clone(), i));
                vars.first = i == 0;
                vars.slotfirst = vars.first;
                vars.last = i + 1 == ins.len();
                vars.slotlast = vars.last;
                print(&vars, p);
            }
        })
    }

    /// The properties of the form name:variable
    fn loop_property(&self, p: &mut Package, name: &str, varname: &str) -> Option<OutputString> {
        let versorted_unless_empty = |p: &mut Package, versions: Vec<usize>| {
            if versions.is_empty() {
                return OutputString::default();
            }
            self.versorted(varname, p, &versions)
        };
        Some(match name {
            "availableversions" | "markedversions" => {
                let mut versions: Vec<usize> = (0..p.versions.len()).collect();
                if name == "markedversions" {
                    if !self.fmt.marked_list.as_ref().is_some_and(|m| m.apply_masks(p, 0)) {
                        return Some(OutputString::default());
                    }
                    versions.retain(|v| p.versions[*v].maskflags & mask::MARKED != 0);
                    if versions.is_empty() {
                        return Some(OutputString::default());
                    }
                }
                match varname.split_once(':') {
                    None => self.versorted(varname, p, &versions),
                    Some((var, _)) if !p.nontrivial_slots => self.versorted(var, p, &versions),
                    Some((_, var)) => self.slotsorted(var, p, &versions),
                }
            }
            "bestversion" | "bestversion*" => {
                versorted_unless_empty(p, p.best(name.ends_with('*')).into_iter().collect())
            }
            "bestslotversions" | "bestslotversions*" => {
                let mut versions = p.best_slots(name.ends_with('*'));
                versions.sort_unstable();
                versorted_unless_empty(p, versions)
            }
            "bestslotupgradeversions" | "bestslotupgradeversions*" => {
                let Context { vardb, ps, .. } = self.context;
                versorted_unless_empty(p, p.best_slots_upgrade(vardb, ps, name.ends_with('*')))
            }
            "installedversions" => self.installed(varname, p),
            _ => return None,
        })
    }

    fn package_property(
        &self,
        p: &mut Package,
        vars: Option<&VersionVariables>,
        name: &str,
    ) -> OutputString {
        if let Some(s) = self.plain_property(p, name) {
            return s;
        }
        if let Some((name, varname)) = name.split_once(':')
            && let Some(s) = self.loop_property(p, name, varname)
        {
            return s;
        }
        if let Some(vars) = vars {
            if let Some(s) = self.version_property(p, vars, name) {
                return s;
            }
        } else {
            // Distinguish unknown properties by means of a dummy version
            let vars = VersionVariables::new(Ver::Installed(Rc::new(vec![Default::default()]), 0));
            if self.version_property(p, &vars, name).is_some() {
                die!(tr("property \"%s\" used outside version context"), name);
            }
        }
        die!(tr("unknown property \"%s\""), name)
    }

    /// The properties of a package
    fn plain_property(&self, p: &mut Package, name: &str) -> Option<OutputString> {
        let Context { header, vardb, ps, .. } = self.context;
        let v = Some(vardb);
        let marked = self.fmt.marked_list.as_ref();
        Some(match name {
            "installed" => flag(!vardb.installed(p).is_empty()),
            "versionlines" => flag(self.fmt.style_version_lines),
            "slotsorted" => flag(self.fmt.slot_sorted),
            "color" => flag(!self.fmt.no_color),
            "havebest" => flag(p.best(false).is_some()),
            "havebest*" => flag(p.best(true).is_some()),
            "category" => p.category.as_str().into(),
            "name" => p.name.as_str().into(),
            "description" => p.desc.as_str().into(),
            "homepage" => p.homepage.as_str().into(),
            "licenses" => p.licenses.as_str().into(),
            "mainrepo" => flag(p.main_repo_key),
            "overlaykey" | "overlayname" if p.largest_overlay == 0 || !p.same_overlay_key => {
                OutputString::default()
            }
            "overlaykey" => self.fmt.overlay_keytext(p.largest_overlay, false),
            "overlayname" => header.overlay(p.largest_overlay).name().into(),
            "binary" => flag(
                p.versions.iter().any(|v| v.bin.have(v, ps, p))
                    || vardb.installed(p).iter().any(|i| i.bin.have(i, ps, p)),
            ),
            "system" => flag(p.is_system()),
            "profile" => flag(p.is_profile()),
            "world" => flag(p.is_world()),
            "world_sets" => flag(p.is_world_sets()),
            "setnames" => join(ps.get_setnames(p, false), " ").as_str().into(),
            "allsetnames" => join(ps.get_setnames(p, true), " ").as_str().into(),
            "upgrade" | "upgradeorinstall" | "bestupgrade" | "bestupgradeorinstall" => {
                let (only_installed, slots) = (name.ends_with('e'), !name.starts_with("best"));
                flag(self.with_recommend_mode(p, |p| p.can_upgrade(v, ps, only_installed, slots)))
            }
            "downgrade" | "bestdowngrade" => {
                let slots = !name.starts_with("best");
                flag(self.with_recommend_mode(p, |p| p.must_downgrade(v, slots)))
            }
            "recommend" | "recommendorinstall" | "bestrecommend" | "bestrecommendorinstall" => {
                let (only_installed, slots) = (name.ends_with('d'), !name.starts_with("best"));
                flag(self.with_recommend_mode(p, |p| p.recommend(v, ps, only_installed, slots)))
            }
            "marked" => flag(marked.is_some_and(|m| m.apply_masks(p, 0))),
            "havemarkedversion" => flag(marked.is_some_and(|m| m.mask_matches(p))),
            "slots" => flag(p.slotlist().len() > 1),
            "slotted" => flag(p.nontrivial_slots),
            "havevirtual" => flag(self.fmt.have_virtual(p, false)),
            "havenonvirtual" => flag(self.fmt.have_virtual(p, true)),
            "havecolliuse" => flag(!p.iuse.is_empty()),
            "colliuse" => self.iuse(&p.iuse, &self.fmt.expand_coll, Expand::No),
            "colliuse*" => self.iuse(&p.iuse, &self.fmt.expand_coll, Expand::Yes),
            "colliuse0" => self.iuse(&p.iuse, &self.fmt.expand_coll, Expand::Omit),
            _ => return None,
        })
    }

    /// The properties of the version in vars
    fn version_property(
        &self,
        p: &mut Package,
        vars: &VersionVariables,
        name: &str,
    ) -> Option<OutputString> {
        let Context { header, vardb, ps, stability } = self.context;
        let (av, ins, index) = match &vars.version {
            Ver::Available(i) => (Some(&p.versions[*i]), None, *i),
            Ver::Installed(ins, i) => (None, Some(&ins[*i]), 0),
        };
        // Either the property of the available or of the installed version
        fn either<T>(
            av: Option<&Version>,
            ins: Option<&InstVersion>,
            a: impl FnOnce(&Version) -> T,
            i: impl FnOnce(&InstVersion) -> T,
        ) -> T {
            match (av, ins) {
                (Some(v), _) => a(v),
                (_, Some(v)) => i(v),
                _ => unreachable!(),
            }
        }
        let basic: &BasicVersion = match (av, ins) {
            (Some(v), _) => v,
            (_, Some(v)) => v,
            _ => unreachable!(),
        };
        let bin: &BinPkg = match (av, ins) {
            (Some(v), _) => &v.bin,
            (_, Some(v)) => &v.bin,
            _ => unreachable!(),
        };
        let slot = || {
            either(
                av,
                ins,
                |v| (v.slot.clone(), v.subslot.clone()),
                |i| {
                    p.guess_slotname(i, Some(vardb), Some("?"));
                    i.slot.borrow().clone()
                },
            )
        };
        let restricted = || {
            either(av, ins, |v| (v.restrict, v.properties), |i| vardb.read_restricted(p, i, header))
        };
        if let Some(name) = name.strip_prefix("restrict") {
            let bit = RESTRICT.iter().find(|r| r.0 == name).map(|r| r.1);
            let bits = if name.is_empty() { u16::MAX } else { bit? };
            return Some(flag(restricted().0 & bits != 0));
        }
        if let Some(name) = name.strip_prefix("properties") {
            let bit = PROPERTIES.iter().find(|r| r.0 == name).map(|r| r.1);
            let bits = if name.is_empty() { u8::MAX } else { bit? };
            return Some(flag(restricted().1 & bits != 0));
        }
        if let Some(format) = name.strip_prefix("date:") {
            let date = |i| date_conv(&self.fmt.rc.get(format), vardb.read_date(p, i));
            return Some(ins.map(date).unwrap_or_default().as_str().into());
        }
        let depend = |index: Option<usize>, brief| {
            let get = |d: &crate::portage::version::Depend| match index {
                Some(i) => (d.raw[i].is_empty(), d.get(i, brief)),
                None => (d.is_empty(), String::new()),
            };
            either(av, ins, |v| get(&v.depend), |i| get(vardb.read_depend(p, i, header)))
        };
        let depend_index = |s: &str| {
            ["depend", "rdepend", "pdepend", "bdepend", "idepend"].iter().position(|d| *d == s)
        };
        if let Some(i) = name.strip_prefix("have").and_then(depend_index) {
            return Some(flag(!depend(Some(i), false).0));
        }
        if let Some(i) = depend_index(name.strip_suffix('*').unwrap_or(name)) {
            return Some(depend(Some(i), name.ends_with('*')).1.as_str().into());
        }
        // Flags which are only set for available versions
        let masked = |bits: u8| flag(av.is_some_and(|v| v.maskflags & bits != 0));
        let keyword = |bits: u8| flag(av.is_some_and(|v| v.keyflags & bits != 0));
        if let Some(name) = name.strip_prefix("was") {
            enum Test {
                Mask(u8),
                Key(u8),
                Missing,
            }
            let test = match name {
                "hardmasked" => Test::Mask(mask::HARD),
                "profilemasked" => Test::Mask(mask::PROFILE),
                "masked" => Test::Mask(mask::PACKAGE),
                "stable" => Test::Key(key::STABLE),
                "unstable" => Test::Key(key::ARCHUNSTABLE),
                "alienstable" => Test::Key(key::ALIENSTABLE),
                "alienunstable" => Test::Key(key::ALIENUNSTABLE),
                "missingkeyword" => Test::Missing,
                "minuskeyword" => Test::Key(key::MINUSKEYWORD),
                "minusunstable" => Test::Key(key::MINUSUNSTABLE),
                // The typo is from the original.
                "minusasterisK" => Test::Key(key::MINUSASTERISK),
                _ => return None,
            };
            if ins.is_some() {
                return Some(OutputString::default());
            }
            let (m, k) = stability.calc_version_flags(false, p, index);
            return Some(flag(match test {
                Test::Mask(bits) => m & bits != 0,
                Test::Key(bits) => k & bits != 0,
                Test::Missing => key::is_missing(k),
            }));
        }
        Some(match name {
            "first" => flag(vars.first),
            "last" => flag(vars.last),
            "slotfirst" => flag(vars.slotfirst),
            "slotlast" => flag(vars.slotlast),
            "oneslot" => flag(vars.oneslot),
            "fullslot" => {
                let (slot, subslot) = slot();
                full_slot(long_slot(&slot), &subslot).as_str().into()
            }
            "isfullslot" => {
                let (slot, subslot) = slot();
                flag(!full_slot(&slot, &subslot).is_empty())
            }
            "slot" => long_slot(&slot().0).into(),
            "isslot" => flag(!["", "0"].contains(&slot().0.as_str())),
            "subslot" => slot().1.as_str().into(),
            "issubslot" => flag(!slot().1.is_empty()),
            "srcuri" => av.map_or("", |v| &v.src_uri).into(),
            "havesrcuri" => flag(av.is_some_and(|v| !v.src_uri.is_empty())),
            "eapi" => either(av, ins, |v| v.eapi.clone(), |i| vardb.read_eapi(p, i).to_string())
                .as_str()
                .into(),
            "version" => basic.full().as_str().into(),
            "plainversion" => basic.plain().as_str().into(),
            "revision" => basic.revision().as_str().into(),
            "overlaynum" => self.overlay(p, av, ins, true, false, true),
            "overlayver" => self.overlay(p, av, ins, true, true, true),
            "overlayplainname*" => self.overlay(p, av, ins, false, false, false),
            "overlayplainname" => self.overlay(p, av, ins, false, false, true),
            "overlayvername*" => self.overlay(p, av, ins, false, true, false),
            "overlayvername" => self.overlay(p, av, ins, false, true, true),
            "versionkeywords" => av.map_or("", |v| &v.full_keywords).into(),
            "versionkeywords*" | "versionekeywords" => {
                if ins.is_some() {
                    return Some(OutputString::default());
                }
                ps.effective_keywords_userprofile(p);
                let v = &p.versions[index];
                let keywords = v.effective_keywords();
                if name.ends_with('*') || keywords != v.full_keywords {
                    keywords.into()
                } else {
                    OutputString::default()
                }
            }
            "isbestupgradeslot*" | "isbestupgradeslot" | "isbestupgrade*" | "isbestupgrade" => {
                let (slots, unstable) = (name.contains("slot"), name.ends_with('*'));
                flag(av.is_some() && p.is_best_upgrade(slots, index, vardb, ps, unstable))
            }
            "markedversion" => flag(
                ins.is_none()
                    && self.fmt.marked_list.as_ref().is_some_and(|m| m.apply_masks(p, 0))
                    && p.versions[index].maskflags & mask::MARKED != 0,
            ),
            "installedversion" => {
                flag(av.is_none_or(|v| vardb.is_installed_version(p, v, header) != 0))
            }
            "haveuse" => flag(either(
                av,
                ins,
                |v| !v.iuse.is_empty(),
                |i| !vardb.read_use(p, i).iuse.is_empty(),
            )),
            "use" | "use*" | "use0" => {
                let expand = match name {
                    "use0" => Expand::Omit,
                    "use" if ins.is_some() => Expand::No,
                    _ => Expand::Yes,
                };
                either(
                    av,
                    ins,
                    |v| self.iuse(&v.iuse, &self.fmt.expand_iuse, expand),
                    |i| self.inst_use(p, i, expand),
                )
            }
            "requireduse" | "haverequireduse" => {
                let v = av.filter(|_| USE_REQUIRED_USE.load(Relaxed));
                let required_use = v.map_or("", |v| &v.required_use);
                if name.starts_with("have") {
                    flag(!required_use.is_empty())
                } else {
                    required_use.into()
                }
            }
            "virtual" => flag(either(
                av,
                ins,
                |v| self.fmt.is_virtual(v.overlay_key),
                |i| vardb.read_overlay(p, i, header) && self.fmt.is_virtual(i.overlay_key.get()),
            )),
            "isbinary" => flag(bin.have(basic, ps, p)),
            "istbz" => flag(bin.have_tbz(basic, ps, p)),
            "isgpkg" => flag(bin.counts(basic, ps, p).0 != 0),
            "ispak" => flag(bin.counts(basic, ps, p).1 != 0),
            "ismultigpkg" => flag(bin.counts(basic, ps, p).0 > 1),
            "ismultipak" => flag(bin.counts(basic, ps, p).1 > 1),
            "gpkgcount" | "pakcount" => {
                let (gpkg, pak) = bin.counts(basic, ps, p);
                let n = if name == "pakcount" { pak } else { gpkg };
                if n == 0 { OutputString::default() } else { number(n) }
            }
            "havedeps" => flag(!depend(None, false).0),
            "ishardmasked" => masked(mask::HARD),
            "isprofilemasked" => masked(mask::PROFILE),
            "ismasked" => masked(mask::PACKAGE),
            "isstable" => keyword(key::STABLE),
            "isunstable" => keyword(key::ARCHUNSTABLE),
            "isalienstable" => keyword(key::ALIENSTABLE),
            "isalienunstable" => keyword(key::ALIENUNSTABLE),
            "ismissingkeyword" => flag(av.is_some_and(|v| key::is_missing(v.keyflags))),
            "isminuskeyword" => keyword(key::MINUSKEYWORD),
            "isminusunstable" => keyword(key::MINUSUNSTABLE),
            "isminusasterisk" => keyword(key::MINUSASTERISK),
            "havemaskreasons" => flag(av.is_some_and(|v| !v.reasons.is_empty())),
            "maskreasons" | "maskreasons*" => {
                let [skip, sep] = if name.ends_with('*') {
                    &self.fmt.maskreasonss
                } else {
                    &self.fmt.maskreasons
                };
                let mut s = OutputString::default();
                if let Some(v) = av {
                    v.reasons_string(&mut s, skip, sep);
                }
                s
            }
            _ => return None,
        })
    }

    fn overlay(
        &self,
        p: &Package,
        av: Option<&Version>,
        ins: Option<&InstVersion>,
        numeric: bool,
        only_noncommon: bool,
        only_nonzero: bool,
    ) -> OutputString {
        let header = self.context.header;
        let known_common = only_noncommon && p.same_overlay_key;
        let key = if let Some(i) = ins {
            if !self.context.vardb.read_overlay(p, i, header) {
                return if !numeric {
                    "?".into()
                } else if self.fmt.no_color || !only_noncommon {
                    "[?]".into()
                } else {
                    self.fmt.bracketed(false, "?")
                };
            }
            let key = i.overlay_key.get();
            if known_common && key == p.largest_overlay {
                return OutputString::default();
            }
            key
        } else if known_common {
            return OutputString::default();
        } else {
            av.map_or(0, |v| v.overlay_key)
        };
        if only_nonzero && key == 0 {
            OutputString::default()
        } else if numeric {
            self.fmt.overlay_keytext(key, !only_noncommon)
        } else {
            header.overlay(key).name().into()
        }
    }

    fn iuse(&self, iuse: &IUseSet, around: &[OutputString; 3], expand: Expand) -> OutputString {
        if expand == Expand::No {
            return iuse.as_vec().join(" ").as_str().into();
        }
        let mut s = OutputString::default();
        let mut expvars: Vec<(&str, OutputString)> = Vec::new();
        for (name, flags) in iuse.natural() {
            let (curr, value) = match self.context.ps.use_expand(name) {
                Some(_) if expand == Expand::Omit => continue,
                Some((var, value)) => (entry(&mut expvars, var), value),
                None => (&mut s, name),
            };
            append_space(curr);
            curr.append_smart(iuse_prefix(flags));
            curr.append_smart(value);
        }
        for (var, values) in &expvars {
            append_expanded(&mut s, around, var, values);
        }
        s
    }

    fn inst_use(&self, p: &Package, i: &InstVersion, expand: Expand) -> OutputString {
        let inst_use = self.context.vardb.read_use(p, i);
        // The set and the unset flags
        let mut plain = <(OutputString, OutputString)>::default();
        let mut expvars: Vec<(&str, (OutputString, OutputString))> = Vec::new();
        for flag in &inst_use.iuse {
            let unset = !inst_use.used.contains(flag);
            let expanded = if expand == Expand::No { None } else { self.context.ps.use_expand(flag) };
            let (lists, value) = match expanded {
                Some(_) if expand == Expand::Omit => continue,
                Some((var, value)) => (entry(&mut expvars, var), value),
                None => (&mut plain, flag.as_str()),
            };
            let curr = if unset && !self.fmt.alpha_use { &mut lists.1 } else { &mut lists.0 };
            append_space(curr);
            let [before, after] = if unset { &self.fmt.unset_use } else { &self.fmt.set_use };
            curr.append(before);
            curr.append_smart(value);
            curr.append(after);
        }
        let concat = |(mut s, unset): (OutputString, OutputString)| {
            if !unset.is_empty() {
                append_space(&mut s);
                s.append(&unset);
            }
            s
        };
        let mut s = concat(plain);
        for (var, lists) in expvars {
            append_expanded(&mut s, &self.fmt.expand_use, var, &concat(lists));
        }
        s
    }
}

/// The value for var which is appended if it does not exist
fn entry<'a, 'b, T: Default>(vars: &'a mut Vec<(&'b str, T)>, var: &'b str) -> &'a mut T {
    let i = vars.iter().position(|v| v.0 == var).unwrap_or_else(|| {
        vars.push((var, T::default()));
        vars.len() - 1
    });
    &mut vars[i].1
}

fn append_expanded(s: &mut OutputString, around: &[OutputString; 3], var: &str, values: &OutputString) {
    let [start, end, after] = around;
    append_space(s);
    s.append(start);
    s.append_smart(var);
    s.append(end);
    s.append(values);
    s.append(after);
}
