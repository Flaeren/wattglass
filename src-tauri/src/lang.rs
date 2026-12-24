//! Lingua dell'interfaccia: italiano o inglese. Di partenza quella del sistema; nelle impostazioni
//! si può fissare. I testi stanno dove si usano (`tr` e `trf!`), quelli delle finestre in ui/i18n.js.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// `pref` è il valore salvato ("it", "en", altro = come il sistema); `system` la lingua del sistema.
fn english_for(pref: &str, system: Option<&str>) -> bool {
    match pref {
        "it" => false,
        "en" => true,
        _ => !system.is_some_and(|l| l.to_ascii_lowercase().starts_with("it")),
    }
}

pub fn set(pref: &str) {
    ENGLISH.store(english_for(pref, sys_locale::get_locale().as_deref()), Ordering::Relaxed);
}

pub fn en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// "it" o "en", per le finestre.
pub fn code() -> &'static str {
    if en() {
        "en"
    } else {
        "it"
    }
}

pub fn tr(it: &'static str, english: &'static str) -> &'static str {
    if en() {
        english
    } else {
        it
    }
}

/// Come `tr`, per i testi con dentro dei valori.
macro_rules! trf {
    ($it:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::lang::en() {
            format!($en $(, $arg)*)
        } else {
            format!($it $(, $arg)*)
        }
    };
}
pub(crate) use trf;

#[cfg(test)]
mod tests {
    use super::english_for;

    #[test]
    fn saved_choice_wins_over_system() {
        assert!(!english_for("it", Some("en-US")));
        assert!(english_for("en", Some("it-IT")));
    }

    #[test]
    fn auto_follows_system_and_falls_back_to_english() {
        for it in ["it", "it-IT", "it_CH", "IT"] {
            assert!(!english_for("auto", Some(it)), "{it}");
        }
        for other in ["en-US", "de-DE", "C", "POSIX"] {
            assert!(english_for("", Some(other)), "{other}");
        }
        assert!(english_for("auto", None));
    }
}
