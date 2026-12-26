//! Pathfinder panel › Trap on groups that change how their members are drawn: the traps between
//! members go inside the group, so its clipping path and opacity apply to them.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Knockout, Node};

use super::clip::{id_of, select, session};
use crate::*;

include!("support/trap_groups.rs");

/// Traps that stay out of the isolated group end isolation mode; those that go inside it don't.
#[test]
fn traps_above_the_isolated_group_end_isolation_mode() {
    let looks: [(&str, Look, bool); 2] = [("knockout", |g| g.knockout = Knockout::On, false), ("see-through", |_| (), true)];
    for (name, look, stays) in looks {
        let mut s = session();
        let (art, group, _) = nested(&mut s, look);
        s.doc_mut().unwrap().choose_isolation(Some(group));
        let new = trap(&mut s, &art);
        assert_eq!(members(&s, group).contains(&new[0]), stays, "{name}");
        assert_eq!(s.doc().unwrap().isolation, stays.then_some(group), "{name}");
    }
}
