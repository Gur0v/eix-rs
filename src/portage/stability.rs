use crate::portage::package::Package;
use crate::portage::settings::PortageSettings;
use crate::portage::version::{
    SAVEKEY_ACCEPT, SAVEKEY_ARCH, SAVEMASK_FILE, SAVEMASK_PROFILE, SAVEMASK_USERPROFILE,
};

/// How keyflags and maskflags of packages are calculated
#[derive(Clone, Copy)]
pub struct SetStability<'a> {
    pub ps: &'a PortageSettings,
    pub local: bool,
    pub filemask_is_profile: bool,
    pub always_accept_keywords: bool,
}

impl SetStability<'_> {
    pub fn set_stability(&self, p: &mut Package) {
        self.set_stability_for(self.local, p);
    }

    pub fn set_stability_for(&self, local: bool, p: &mut Package) {
        match &self.ps.user_config {
            Some(user) if local => {
                // The original passes filemask_is_profile accidentally as the check flags.
                user.set_masks(self.ps, p, self.filemask_is_profile as u32, false);
                user.set_keyflags(self.ps, p, 0);
            }
            _ => {
                self.ps.set_masks(p, self.filemask_is_profile);
                self.ps.set_keyflags(p, self.always_accept_keywords);
            }
        }
    }

    /// The maskflags and keyflags of the version with this index
    pub fn calc_version_flags(&self, local: bool, p: &mut Package, version: usize) -> (u8, u8) {
        let mask_index = match (self.filemask_is_profile, local) {
            (true, _) => SAVEMASK_FILE,
            (false, true) => SAVEMASK_USERPROFILE,
            (false, false) => SAVEMASK_PROFILE,
        };
        let key_index =
            if local || self.always_accept_keywords { SAVEKEY_ACCEPT } else { SAVEKEY_ARCH };
        let v = &p.versions[version];
        if let (Some(m), Some(k)) = (v.saved_masks[mask_index], v.saved_keywords[key_index]) {
            return (m, k);
        }
        let saved = p.save_flags();
        self.set_stability_for(local, p);
        let v = &p.versions[version];
        let ret = (v.maskflags, v.keyflags);
        p.restore_flags(&saved);
        ret
    }
}
