//! Which confirmation an action needs before it may change something in AWS.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// Changes something that can be changed back, e.g. a redeploy or starting a server.
    Change,
    /// Deletes or stops something, e.g. deleting a file or stopping a server.
    Destructive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    YesNo,
    /// The user has to type this text, usually the name of the resource.
    TypeName(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Safety {
    pub read_only: bool,
    /// The profile matches `protected_profiles` in the settings.
    pub protected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("read-only mode: nothing can be changed (started with --read-only or read_only = true)")]
pub struct Blocked;

pub fn confirmation(risk: Risk, target: &str, safety: Safety) -> Result<Confirmation, Blocked> {
    if safety.read_only {
        return Err(Blocked);
    }
    Ok(match risk {
        Risk::Change if !safety.protected => Confirmation::YesNo,
        Risk::Change | Risk::Destructive => Confirmation::TypeName(target.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: Safety = Safety {
        read_only: false,
        protected: false,
    };
    const PROTECTED: Safety = Safety {
        read_only: false,
        protected: true,
    };

    #[test]
    fn read_only_blocks_everything() {
        let safety = Safety {
            read_only: true,
            protected: false,
        };
        assert_eq!(confirmation(Risk::Change, "x", safety), Err(Blocked));
        assert_eq!(confirmation(Risk::Destructive, "x", safety), Err(Blocked));
    }

    #[test]
    fn a_change_needs_yes_unless_protected() {
        assert_eq!(
            confirmation(Risk::Change, "web", OPEN),
            Ok(Confirmation::YesNo)
        );
        assert_eq!(
            confirmation(Risk::Change, "web", PROTECTED),
            Ok(Confirmation::TypeName("web".into()))
        );
    }

    #[test]
    fn destructive_always_needs_the_name() {
        for safety in [OPEN, PROTECTED] {
            assert_eq!(
                confirmation(Risk::Destructive, "bucket", safety),
                Ok(Confirmation::TypeName("bucket".into()))
            );
        }
    }
}
