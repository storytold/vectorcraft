//! Document-local parametric drawing commands. Behavioral references:
//! Autodesk Inventor Help, "To Apply Geometric Constraints", "To Work with Sketch
//! Dimensions", and "Expression Reference for Numeric Parameters". Geometry is
//! in VectorCraft's document coordinates (points, positive Y down).
use super::{CommandSpec, EngineError, Result, Session, cmd, has_doc};
use craft_geom::Point;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use vectorcraft_doc::{Document, NodeId, Selection};
pub mod display;
mod expr;
mod geometry;
pub(crate) mod infer;
mod solve;
use geometry::{Feature, Shape, read};
pub use geometry::{hit, location};

const KEY: &str = "vectorcraft.parametric.v1";
fn err(text: impl ToString) -> EngineError {
    EngineError::Other(text.to_string())
}
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "parametric.edit",
            "Edit parametric sketch",
            [],
            None,
            "{action: add|update|remove|parameter|unset|offset, kind?, picks?: [{node, sub?, part?}], index?, name?, expression?, reference?, offset?: [x,y], position?: [x,y]}. Omitting picks uses the current selection. Lengths in pt and angles in degrees.",
            has_doc,
            command
        ),
        cmd!(query "parametric.inspect","Inspect parametric sketch",[],None,"{} → {sketch,selection,choices,measurements,values}",has_doc,inspect),
    ]
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Part {
    #[default]
    Object,
    Anchor(usize),
    Segment(usize),
    Center,
}
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Pick {
    pub node: NodeId,
    #[serde(default)]
    pub sub: usize,
    #[serde(default)]
    pub part: Part,
}
impl Pick {
    pub fn object(node: NodeId) -> Self {
        Self { node, sub: 0, part: Part::Object }
    }
    pub fn label(self) -> String {
        let suffix = match self.part {
            Part::Object => String::new(),
            Part::Center => " center".into(),
            Part::Anchor(i) => format!(" point {}", i.saturating_add(1)),
            Part::Segment(i) => format!(" edge {}", i.saturating_add(1)),
        };
        format!("#{}{suffix}", self.node.0)
    }
}
pub fn selection(sel: &Selection) -> Vec<Pick> {
    let mut picks = vec![];
    for &node in &sel.objects {
        if let Some(items) = sel.segments.get(&node).filter(|a| !a.is_empty()) {
            picks.extend(items.iter().map(|&(sub, i)| Pick { node, sub, part: Part::Segment(i) }));
        } else if let Some(items) = sel.anchors.get(&node).filter(|a| !a.is_empty()) {
            picks.extend(items.iter().map(|&(sub, i)| Pick { node, sub, part: Part::Anchor(i) }));
        } else {
            picks.push(Pick::object(node))
        }
        if picks.len() > 4 {
            break;
        }
    }
    picks
}
macro_rules! kinds {
    ($($id:ident => $label:literal),+) => {
        #[derive(Debug,Copy,Clone,Eq,PartialEq,Serialize,Deserialize)]
        #[serde(rename_all="camelCase")]
        pub enum Kind{$($id),+}
        impl Kind{
            pub const ALL:&'static [Self]=&[$(Self::$id),+];
            pub fn label(self)->&'static str{match self{$(Self::$id=>$label),+}}
        }
    }
}
kinds! {
    Parallel=>"Parallel",Perpendicular=>"Perpendicular",Equal=>"Equal",Collinear=>"Collinear",
    Horizontal=>"Horizontal",Vertical=>"Vertical",Coincident=>"Coincident",Midpoint=>"Midpoint",
    Fix=>"Fix",Concentric=>"Concentric",Coradial=>"Coradial",Tangent=>"Tangent",
    PointOnCircle=>"Point on circle",PointOnEllipse=>"Point on ellipse",PointOnSpline=>"Point on spline",
    Symmetric=>"Symmetric",Parallelogram=>"Parallelogram",SplineContact=>"Spline contact",Curvature=>"Smooth curvature",
    Distance=>"Distance",DistanceX=>"Horizontal distance",DistanceY=>"Vertical distance",Angle=>"Angle",
    Radius=>"Radius",Diameter=>"Diameter",ArcLength=>"Arc length",DistanceToLine=>"Normal distance",
    DoubledDistance=>"Double distance",Clearance=>"Clearance",ProfileFirst=>"First size",ProfileSecond=>"Second size"
}
use Kind::*;
impl Kind {
    pub fn dimension(self) -> bool {
        matches!(
            self,
            Distance
                | DistanceX
                | DistanceY
                | Angle
                | Radius
                | Diameter
                | ArcLength
                | DistanceToLine
                | DoubledDistance
                | Clearance
                | ProfileFirst
                | ProfileSecond
        )
    }
    pub fn unit(self) -> &'static str {
        if self == Angle { "°" } else { " pt" }
    }
    pub fn title(self, doc: &Document, picks: &[Pick]) -> &'static str {
        match (self, picks.first().and_then(|p| read(doc, *p).ok()).map(|g| g.shape)) {
            (ProfileFirst, Some(Shape::Rect)) => "Width",
            (ProfileSecond, Some(Shape::Rect)) => "Height",
            (ProfileFirst, Some(Shape::Ellipse)) => "X radius",
            (ProfileSecond, Some(Shape::Ellipse)) => "Y radius",
            (ProfileFirst, Some(Shape::Polygon)) => "Polygon radius",
            (Distance, Some(Shape::Curve)) => "Chord length",
            _ => self.label(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Rule {
    pub kind: Kind,
    pub picks: Vec<Pick>,
    #[serde(default)]
    pub expression: String,
    #[serde(default)]
    pub reference: bool,
    #[serde(default)]
    pub offset: [f64; 2],
    // An open value field or captured label drag must not follow a deleted
    // dimension to an identical replacement. Older drawings have no ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dimension_id: Option<NodeId>,
    #[serde(default)]
    fixed: Vec<f64>,
    #[serde(default)]
    topology: Vec<usize>,
    // Bits identify directed picks that now run opposite to the authored dimension.
    // Keep the formula unchanged, including references to named parameters.
    #[serde(default)]
    turned: u8,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Sketch {
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub parameters: BTreeMap<String, String>,
}
impl Rule {
    // A fixed path joined to another path still fixes exactly its original
    // spans, starting at the remapped segment. Keep a single removable rule.
    fn fixed_spans(&self) -> usize {
        if self.kind == Fix { self.fixed.len().saturating_sub(8) / 8 } else { 0 }
    }

    fn features(&self, doc: &Document) -> Result<Vec<Feature>> {
        if let [p] = self.picks.as_slice()
            && matches!(p.part, Part::Segment(_))
            && self.fixed_spans() > 1
        {
            return Ok(vec![geometry::read_spans(doc, *p, self.fixed_spans())?]);
        }
        let mut g = features(doc, &self.picks)?;
        for (i, f) in g.iter_mut().enumerate() {
            if self.turned & (1 << i) != 0 {
                std::mem::swap(&mut f.a, &mut f.b);
            }
        }
        Ok(g)
    }
    /// Measure the same directed ends as when the dimension was made.
    pub fn measure(&self, doc: &Document) -> Result<f64> {
        measured(self.kind, &self.features(doc)?)
    }
    pub fn guide(&self, doc: &Document) -> Option<display::Guide> {
        display::from_features(self.kind, &self.features(doc).ok()?)
    }

    pub fn matches_topology(&self, doc: &Document) -> bool {
        self.picks.len() == self.topology.len()
            && self.picks.iter().zip(&self.topology).all(|(&pick, &stamp)| geometry::topology(doc, pick).ok() == Some(stamp))
    }
}
impl Sketch {
    pub fn present(doc: &Document) -> bool {
        doc.unknown.contains_key(KEY)
    }
    pub fn load(doc: &Document) -> Result<Self> {
        let Some(v) = doc.unknown.get(KEY) else { return Ok(Self::default()) };
        let sketch: Self =
            serde_json::from_value(v.clone()).map_err(|_| err("The parametric data could not be read. The original data was preserved."))?;
        if sketch.rules.len() > 256
            || sketch.parameters.len() > 128
            || sketch.rules.iter().any(|r| r.picks.is_empty() || r.picks.len() > 4 || r.expression.len() > 256)
        {
            return Err(err("Parametric data exceeds the supported sketch size."));
        }
        Ok(sketch)
    }
    pub fn values(&self) -> Result<BTreeMap<String, f64>> {
        expr::parameters(&self.parameters)
    }
    fn save(&self, doc: &mut Document) -> Result<()> {
        if self.rules.is_empty() && self.parameters.is_empty() {
            doc.unknown.remove(KEY);
        } else {
            doc.unknown.insert(KEY.into(), serde_json::to_value(self).map_err(err)?);
        }
        Ok(())
    }
}

fn features(doc: &Document, picks: &[Pick]) -> Result<Vec<Feature>> {
    if !(1..=4).contains(&picks.len()) {
        return Err(err("Select one to four paths, segments or points."));
    }
    picks.iter().map(|&p| read(doc, p)).collect()
}
fn allowed(kind: Kind, g: &[Feature]) -> bool {
    use Shape::*;
    let points = g.iter().filter(|a| a.shape == Pt).count();
    let lines = g.iter().filter(|a| a.shape == Line).count();
    let circles = g.iter().filter(|a| a.round()).count();
    let curves = g.iter().filter(|a| a.shape == Curve).count();
    let n = g.len();
    match kind {
        Fix => n == 1,
        Horizontal | Vertical => (n == 1 && lines == 1) || (n == 2 && points == 2),
        Parallel | Perpendicular | Angle => n == 2 && lines == 2,
        Collinear => (n == 2 && (lines == 2 || lines == 1 && points == 1)) || (n == 3 && points == 3),
        Equal => n == 2 && (lines == 2 || circles == 2),
        Coincident => n == 2 && (points == 2 || points == 1 && g.iter().any(|a| matches!(a.shape, Line | Circle | Arc | Ellipse | Curve))),
        Midpoint => (n == 2 && points == 1 && lines == 1) || (n == 3 && points == 3),
        Concentric => n == 2 && g.iter().all(|a| a.round() || a.shape == Ellipse),
        Coradial => n == 2 && circles == 2,
        PointOnCircle => n == 2 && points == 1 && circles == 1,
        PointOnEllipse => n == 2 && points == 1 && g.iter().any(|a| a.shape == Ellipse),
        PointOnSpline => n == 2 && points == 1 && curves == 1,
        Tangent => n == 2 && (circles == 2 || circles == 1 && lines == 1 || curves >= 1 && curves + lines == 2),
        SplineContact => n == 2 && curves >= 1 && curves + lines == 2,
        Curvature => n == 2 && curves >= 1 && curves + lines == 2,
        Symmetric => {
            n == 3
                && (points == 2 && lines == 1
                    || g[2].shape == Line
                        && (lines == 3 || g[0].shape == Circle && g[1].shape == Circle || curves == 2 && g[0].spans.len() == g[1].spans.len()))
        }
        Parallelogram => n == 4 && (points == 4 || lines == 4),
        Distance | DistanceX | DistanceY => {
            (n == 1 && (lines == 1 || curves == 1))
                || (n == 2 && g.iter().all(|a| a.shape == Pt || a.round() || a.shape == Ellipse))
                || (kind != Distance && n == 1 && points == 1)
        }
        Radius | Diameter => n == 1 && circles == 1,
        ArcLength => n == 1 && matches!(g[0].shape, Arc | Curve),
        DistanceToLine => n == 2 && lines >= 1 && (lines == 2 || points == 1 || circles == 1),
        DoubledDistance => n == 2 && lines == 1 && points == 1,
        Clearance => n == 2 && circles >= 1 && (lines + points + circles == 2),
        ProfileFirst => n == 1 && matches!(g[0].shape, Rect | Ellipse | Polygon),
        ProfileSecond => n == 1 && matches!(g[0].shape, Rect | Ellipse),
    }
}
pub fn choices(doc: &Document, picks: &[Pick]) -> Vec<Kind> {
    let Ok(geo) = features(doc, picks) else { return vec![] };
    Kind::ALL.iter().copied().filter(|&kind| allowed(kind, &geo)).collect()
}
pub fn measure(doc: &Document, kind: Kind, picks: &[Pick]) -> Result<f64> {
    measured(kind, &features(doc, picks)?)
}
fn measured(kind: Kind, geo: &[Feature]) -> Result<f64> {
    if !kind.dimension() || !allowed(kind, geo) {
        return Err(err("Choose compatible geometry for this dimension."));
    }
    solve::measure(kind, geo)
}
pub fn label_point(doc: &Document, picks: &[Pick]) -> Option<Point> {
    let mut sum = Point::ZERO;
    for p in picks {
        sum += location(doc, *p)?.to_vec2()
    }
    (!picks.is_empty()).then(|| Point::ZERO + sum.to_vec2() / picks.len() as f64)
}
fn inspect(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let sketch = Sketch::load(&st.doc)?;
    let picks = selection(&st.selection);
    let measurements: Vec<_> = sketch.rules.iter().map(|r| r.measure(&st.doc).ok()).collect();
    Ok(json!({"sketch":sketch,"selection":picks,"choices":choices(&st.doc,&picks),"measurements":measurements,"values":sketch.values()?}))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Edit {
    Add {
        kind: Kind,
        #[serde(default)]
        picks: Option<Vec<Pick>>,
        #[serde(default)]
        expression: String,
        #[serde(default)]
        reference: bool,
        #[serde(default)]
        offset: [f64; 2],
        #[serde(default)]
        position: Option<[f64; 2]>,
    },
    Update {
        index: usize,
        expression: String,
        #[serde(default)]
        reference: bool,
    },
    Remove {
        index: usize,
    },
    Offset {
        index: usize,
        offset: [f64; 2],
    },
    Parameter {
        name: String,
        expression: String,
    },
    Unset {
        name: String,
    },
}
fn command(s: &mut Session, p: &Value) -> Result<Value> {
    let edit: Edit = serde_json::from_value(p.clone()).map_err(err)?;
    s.edit("Edit parametric sketch", move |doc, sel| {
        let mut sketch = Sketch::load(doc)?;
        let missing = || err("That sketch rule no longer exists.");
        let mut changed = None;
        let mut placement = None;
        // An older editor may have stranded several rules. Removing one must
        // never require solving the other stale references first.
        let needs_solve = !matches!(&edit, Edit::Offset { .. } | Edit::Remove { .. });
        match edit {
            Edit::Add { kind, picks, expression, reference, offset, position } => {
                placement = position;
                if offset.iter().any(|x| !x.is_finite() || x.abs() > 1e6) {
                    return Err(err("Label offset out of range."));
                }
                let picks = picks.unwrap_or_else(|| selection(sel));
                if picks.is_empty() || picks.len() > 4 || picks.iter().enumerate().any(|(i, p)| picks[..i].contains(p) || !doc.is_editable(p.node)) {
                    return Err(err("Choose distinct features on unlocked artwork."));
                }
                let geo = features(doc, &picks)?;
                if !allowed(kind, &geo) {
                    return Err(err("These features cannot use that rule."));
                }
                if sketch.rules.len() >= 256 {
                    return Err(err("The drawing already has 256 rules."));
                }
                if sketch.rules.iter().any(|r| r.kind == kind && r.picks == picks) {
                    return Err(err("That rule already exists. Edit it in the sketch panel."));
                }
                if !kind.dimension() && (reference || !expression.is_empty()) {
                    return Err(err("Only dimensions accept values."));
                }
                let fixed = if kind == Fix { geo[0].coordinates() } else { vec![] };
                let topology = picks.iter().map(|p| geometry::topology(doc, *p)).collect::<Result<_>>()?;
                changed = Some(sketch.rules.len());
                let dimension_id = kind.dimension().then(|| doc.alloc_id());
                sketch.rules.push(Rule { kind, picks, expression, reference, offset, dimension_id, fixed, topology, turned: 0 });
            }
            Edit::Update { index, expression, reference } => {
                let r = sketch.rules.get_mut(index).ok_or_else(missing)?;
                if !r.kind.dimension() {
                    return Err(err("Select a dimension to change its value."));
                }
                r.expression = expression;
                r.reference = reference;
                changed = Some(index)
            }
            Edit::Remove { index } => {
                if index >= sketch.rules.len() {
                    return Err(missing());
                }
                sketch.rules.remove(index);
            }
            Edit::Offset { index, offset } => {
                if offset.iter().any(|x| !x.is_finite() || x.abs() > 1e6) {
                    return Err(err("Label offset out of range."));
                }
                sketch.rules.get_mut(index).ok_or_else(missing)?.offset = offset;
            }
            Edit::Parameter { name, expression } => {
                sketch.parameters.insert(name, expression);
            }
            Edit::Unset { name } => {
                sketch.parameters.remove(&name);
            }
        }
        if sketch.rules.iter().any(|r| r.expression.len() > 256) {
            return Err(err("Dimension formula exceeds 256 bytes."));
        }
        if needs_solve {
            solve::apply(doc, &sketch, &sketch.values()?, None, changed)?
        }
        // A new driving dimension can move its own midpoint. Only convert
        // the clicked location to a relative label offset after solving.
        if let Some([x, y]) = placement
            && let Some(i) = changed
        {
            let r = sketch.rules.get_mut(i).ok_or_else(missing)?;
            let center = label_point(doc, &r.picks).ok_or_else(missing)?;
            r.offset = [x - center.x, y - center.y];
            if r.offset.iter().any(|x| !x.is_finite() || x.abs() > 1e6) {
                return Err(err("Label offset out of range."));
            }
        }
        sketch.save(doc)?;
        Ok(json!({"index":changed,"rules":sketch.rules.len()}))
    })
}

// A filter can return only its inputs and new art. The solve that follows
// must not turn that into permission to reshape a linked path elsewhere.
pub(super) fn check_filter_scope(before: &Document, doc: &Document, inputs: &[NodeId]) -> Result<()> {
    if !Sketch::present(doc) {
        return Ok(());
    }
    let Ok(sketch) = Sketch::load(doc) else { return Ok(()) };
    let inputs: std::collections::HashSet<_> = inputs.iter().copied().collect();
    for pick in sketch.rules.iter().filter(|r| !r.reference).flat_map(|r| &r.picks) {
        let id = pick.node;
        if !inputs.contains(&id)
            && let (Some(old), Some(new)) = (before.node(id), doc.node(id))
            && old.path_data() != new.path_data()
            // The filter receives a compound as one input, including its contours.
            && !before.ancestry(id).is_some_and(|path| path.iter().any(|p| inputs.contains(p)))
        {
            return Err(err("A parametric rule would move artwork outside the filter inputs. Include the linked paths and try again."));
        }
    }
    Ok(())
}

// Every edit and interactive preview goes through the existing transaction.
// Returning an error here rolls the entire edit back, including geometry and IDs.
pub(crate) fn enforce(before: &Document, doc: &mut Document) -> Result<Option<Sketch>> {
    if !Sketch::present(doc) {
        return Ok(None);
    }
    // Opaque data stays untouched, just as in an editor without sketch support.
    // Explicit sketch commands still report the load error.
    let Ok(mut sketch) = Sketch::load(doc) else { return Ok(None) };
    if doc.unknown.get(KEY) == before.unknown.get(KEY) {
        let count = sketch.rules.len();
        sketch.rules.retain(|rule| rule.picks.iter().all(|p| doc.node(p.node).is_some() || before.node(p.node).is_none()));
        if count != sketch.rules.len() {
            sketch.save(doc)?
        }
        if sketch.geometry_changed(before, doc) {
            solve::apply(doc, &sketch, &sketch.values()?, Some(before), None)?;
        }
    }
    Ok(Some(sketch))
}

impl Sketch {
    fn geometry_changed(&self, before: &Document, doc: &Document) -> bool {
        self.rules.iter().flat_map(|r| &r.picks).any(|p| doc.node(p.node) != before.node(p.node))
    }

    // Recovery in an older file may take several removals. Only skip validation
    // when deleting a rule left every other rule, parameter and picked node intact.
    fn only_removed_rule(&self, before: &Document, doc: &Document) -> bool {
        let Ok(mut old) = Sketch::load(before) else { return false };
        if old.rules.len() != self.rules.len() + 1 || old.parameters != self.parameters || old.geometry_changed(before, doc) {
            return false;
        }
        let index = old.rules.iter().zip(&self.rules).position(|(a, b)| a != b).unwrap_or(self.rules.len());
        old.rules.remove(index);
        old.rules == self.rules
    }

    // Dependent artwork can move after the solve. Refuse conflicts here:
    // moving that geometry again would leave the bindings out of date.
    pub(crate) fn validate_refresh(&self, before: &Document, doc: &Document) -> Result<()> {
        if self.geometry_changed(before, doc) || (doc.unknown.get(KEY) != before.unknown.get(KEY) && !self.only_removed_rule(before, doc)) {
            solve::validate(doc, self)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
