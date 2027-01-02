use std::collections::HashMap;

use super::kind::NodeKind;
use super::{Arc, Color, Deserialize, Node, Paint, Serialize, yes};
use crate::{Appearance, Effect, Shared};

/// Opacity mask: the luminance of the mask art sets the object's opacity (white = opaque).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpacityMask {
    /// Mask art in document coordinates.
    pub art: Arc<Node>,
    /// Clip: outside the mask art is hidden. Off: outside the mask art stays visible.
    #[serde(default = "yes")]
    pub clip: bool,
    /// Invert the mask's luminance.
    #[serde(default)]
    pub invert: bool,
    /// Disabled masks are kept but not applied.
    #[serde(default)]
    pub disabled: bool,
    /// Linked masks move with the object.
    #[serde(default = "yes")]
    pub linked: bool,
}

impl OpacityMask {
    pub fn new(art: Node, clip: bool) -> Self {
        Self { art: Arc::new(art), clip, invert: false, disabled: false, linked: true }
    }

    /// The art as an enabled mask draws it: its root object draws also when it is hidden.
    pub fn drawn_art(&self) -> Arc<Node> {
        if self.art.visible { Arc::clone(&self.art) } else { Arc::new(Node { visible: true, ..(*self.art).clone() }) }
    }

    /// What identifies this mask while its art stays in memory.
    pub fn id(&self) -> MaskId {
        MaskId { art: Arc::as_ptr(&self.art) as usize, clip: self.clip, invert: self.invert }
    }

    /// The masks that drawing `parts` uses more than once, with the objects that use each. The
    /// parts a clipping path paints ([`Node::clip_paint`]) are copies of it, so they share its
    /// mask. A writer that draws a shared mask once does work that grows with the number of masks
    /// nested in one another; drawing the mask for each part doubles the work at every level. The
    /// objects read are the parts and the members of the plain groups in them, hidden ones
    /// included, and not the art of the masks.
    pub fn shared_by<'a>(parts: impl IntoIterator<Item = &'a Arc<Node>>) -> HashMap<MaskId, Vec<&'a Arc<Node>>> {
        let mut uses: HashMap<MaskId, Vec<&Arc<Node>>> = HashMap::new();
        let mut left: Vec<&Arc<Node>> = parts.into_iter().collect();
        while let Some(n) = left.pop() {
            if let Some(m) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
                uses.entry(m.id()).or_default().push(n);
            }
            if let NodeKind::Group { children, clip: false } = &n.kind {
                left.extend(children);
            }
        }
        uses.retain(|_, users| users.len() > 1);
        uses
    }
}

/// The art of the opacity masks that one pass over some trees has changed: the objects that shared a
/// mask share the changed one, so the pass makes one copy of it however many objects have it. By the
/// address of the art before the change, which is kept here so that no other art gets that address.
/// One value serves one pass, whose change gives equal art the same result. It also keeps what the search of
/// such a pass found in each art ([`Self::holds`]).
#[derive(Debug, Default)]
pub struct ChangedMasks {
    made: HashMap<*const Node, (Arc<Node>, Option<Arc<Node>>)>,
    found: HashMap<*const Node, (Arc<Node>, bool)>,
}

impl ChangedMasks {
    /// What `change` makes of `art`, the art of an opacity mask: `None` when it makes nothing new.
    /// `change` runs once for each art, and gets this value for the masks in the art. Art with one owner is
    /// kept too: trees can share the object that has the mask.
    pub fn changed(&mut self, art: &Arc<Node>, change: impl FnOnce(&Arc<Node>, &mut Self) -> Option<Arc<Node>>) -> Option<Arc<Node>> {
        if let Some((_, made)) = self.made.get(&Arc::as_ptr(art)) {
            return made.clone();
        }
        let made = change(art, self);
        self.made.insert(Arc::as_ptr(art), (art.clone(), made.clone()));
        made
    }

    /// Whether `search` finds something in `art`, the art of an opacity mask. `search` runs once for each art,
    /// and gets this value for the masks in the art. All searches of one pass look for the same thing.
    pub(crate) fn holds(&mut self, art: &Arc<Node>, search: impl FnOnce(&Arc<Node>, &mut Self) -> bool) -> bool {
        if let Some((_, found)) = self.found.get(&Arc::as_ptr(art)) {
            return *found;
        }
        let found = search(art, self);
        self.found.insert(Arc::as_ptr(art), (art.clone(), found));
        found
    }
}

/// An opacity mask by the address of its art and how it applies ([`OpacityMask::id`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MaskId {
    art: usize,
    clip: bool,
    invert: bool,
}

/// Every paint, shadow and glow of `n` (and its children) white, opacities kept: an alpha mask's art
/// as an opacity mask's, whose luminance over the black outside the art is then the art's alpha.
/// Images, patterns, symbols and SVG filters keep their colors.
/// A child that shares its parent's appearance (a subpath of a compound path) goes on sharing it.
pub fn whiten(n: &mut Node) {
    whiten_in(n, None);
}

/// The shadows and glows of `effects` white, a shadow with Darkness too. They blend normally: some
/// modes, as Difference, make white over white dark.
fn whiten_effects(effects: &mut [Effect]) {
    for e in effects {
        if matches!(e.id.as_str(), "stylize.dropShadow" | "stylize.innerGlow" | "stylize.outerGlow") {
            let mut params = e.params.as_object().cloned().unwrap_or_default();
            params.insert("color".into(), Color::WHITE.to_hex().into());
            params.insert("shade".into(), "color".into());
            params.insert("mode".into(), "normal".into());
            e.params = params.into();
        }
    }
}

/// [`whiten`] for `n` in a parent whose appearance, before and after, is `parent`.
fn whiten_in(n: &mut Node, parent: Option<(&Shared<Appearance>, &Shared<Appearance>)>) {
    let white = |p: &mut Paint| match p {
        Paint::Solid { color, swatch, tint } => {
            (*color, *swatch, *tint) = (Color::WHITE, None, 1.0);
        }
        Paint::Gradient(g) => {
            for s in &mut g.gradient.stops {
                (s.color, s.swatch, s.tint) = (Color::WHITE, None, 1.0);
            }
        }
        Paint::None | Paint::Pattern { .. } => {}
    };
    let before = n.appearance.clone();
    match parent {
        Some((was, now)) if Shared::ptr_eq(&before, was) => n.appearance = now.clone(),
        _ => {
            let look = &mut *n.appearance;
            whiten_effects(&mut look.effects);
            for item in &mut look.items {
                white(item.paint_mut());
                whiten_effects(item.effects_mut());
            }
        }
    }
    match &mut n.kind {
        NodeKind::Mesh(m) => m.points.iter_mut().for_each(|p| p.set_paint(&Paint::solid(Color::WHITE))),
        NodeKind::Text(t) => t.runs.iter_mut().for_each(|r| {
            white(&mut r.style.fill);
            white(&mut r.style.stroke);
        }),
        _ => {}
    }
    let after = n.appearance.clone();
    if let Some(ch) = n.children_mut() {
        for c in ch {
            whiten_in(Arc::make_mut(c), Some((&before, &after)));
        }
    }
}

/// Knockout Group state of a container (the Transparency panel's three-state checkbox). In a
/// knockout group each child composites against the group's backdrop, so it hides the children
/// below it instead of showing them through its transparency. Neutral passes the enclosing
/// group's setting through to the children. Files from before the three states stored a bool:
/// `true` loads as On, `false` as Neutral.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Knockout {
    #[default]
    Neutral,
    Off,
    On,
}

impl Knockout {
    pub const ALL: [Knockout; 3] = [Knockout::Neutral, Knockout::Off, Knockout::On];

    /// Name in files and command parameters.
    pub fn label(self) -> &'static str {
        match self {
            Knockout::Neutral => "neutral",
            Knockout::Off => "off",
            Knockout::On => "on",
        }
    }
    /// A name ([`Self::label`], any case) or a bool as older files and commands wrote it.
    pub fn from_value(v: &serde_json::Value) -> Option<Self> {
        match v {
            serde_json::Value::Bool(b) => Some(Self::from(*b)),
            serde_json::Value::String(s) => Self::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(s.trim())),
            _ => None,
        }
    }
    /// The state a click on the checkbox moves to: on → neutral → off → on.
    pub fn cycle(self) -> Self {
        match self {
            Knockout::On => Knockout::Neutral,
            Knockout::Neutral => Knockout::Off,
            Knockout::Off => Knockout::On,
        }
    }
    /// Whether children of a group with this state knock each other out, inside a group (or page)
    /// where that is `enclosing`.
    pub fn resolve(self, enclosing: bool) -> bool {
        match self {
            Knockout::Neutral => enclosing,
            Knockout::Off => false,
            Knockout::On => true,
        }
    }
}

impl From<bool> for Knockout {
    fn from(b: bool) -> Self {
        if b { Knockout::On } else { Knockout::Neutral }
    }
}

impl Serialize for Knockout {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.label())
    }
}

impl<'de> Deserialize<'de> for Knockout {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Self::from_value(&v).ok_or_else(|| serde::de::Error::custom(format!("invalid knockout {v}")))
    }
}
