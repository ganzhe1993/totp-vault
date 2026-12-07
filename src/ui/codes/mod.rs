//! Codes list, add/edit forms, recycle bin and the bottom navigation.

use rune::{col, el, icon, row, text, El, Key, KeyEvent, TextEdit, Tx};
use rune_kit::{Field, Kit, TextInput};

use crate::i18n;
use crate::model::{Entry, ScanPhase, ScanTarget, Screen, State, Swipe};
use crate::theme::{metrics, AppTheme};
use crate::ui::{self, icons, CAPTION, CODE, LABEL};

mod add;
mod list;
mod nav;
mod trash;

pub use add::add;
pub use list::{codes, menu};
pub use nav::nav;
pub use trash::trash;

/// Opens the editor for `key`, filling the form with the account's current values.
fn begin_edit(s: &mut State, key: &str) {
    s.selected_key = Some(key.to_string());
    s.edit_key = Some(key.to_string());
    if let Some(e) = s.entries.iter().find(|e| e.key == key) {
        s.add.fill(&e.plain);
    }
    s.go(Screen::Edit);
}

fn choice<F>(t: &AppTheme, label: &str, active: bool, key: &str, on: F) -> El
where
    F: Fn(&mut State, &mut rune::Tx) + 'static,
{
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .grow(1.0)
        .h(38.0)
        .center()
        .radius(11.0)
        .fill(if active { t.brand_soft } else { t.surface_2 })
        .border(1.0, if active { t.brand } else { t.line })
        .hover(t.line)
        .on_press_tx(on)
        .child(
            text(label.to_string())
                .font(LABEL)
                .color(if active { t.brand } else { t.text }),
        )
}
