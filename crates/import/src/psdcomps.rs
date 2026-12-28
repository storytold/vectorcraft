//! The layer comps of a PSD or PSB document, for `document.open` and `file.place`
//! with `layerComp` and for the Layer Comp choice of PSD Import Options
//! (<https://helpx.adobe.com/illustrator/desktop/add-and-import-files/import-from-other-apps/photoshop-import-options.html>).
//! The comps are image resource 1065, a version-16 descriptor, as the public file format
//! specification (<https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/>) lists it. The
//! descriptor's keys, and each layer's settings for the comps in the `cmls` item of its `shmd`
//! (metadata setting) block, are read as the MIT-licensed ag-psd reads them
//! (<https://github.com/Agamnentzar/ag-psd>, `src/imageResources.ts` and `src/additionalInfo.ts`).
//!
//! A comp has an id, a name, a comment, and whether it records the layers' visibility, position
//! and appearance. A layer's settings for a comp hold what the comp records for it: whether it is
//! shown, how far it is moved, and its opacity, fill opacity, blend mode and knockout. VectorCraft
//! applies a layer's offset to its stored pixel and mask positions. A group's offset moves only
//! its mask. Each child uses its own offset, if recorded. Layers keep their stored values for
//! settings the comp omits. Placed layers keep their stored pixels when the comp picks an
//! internal layer comp for them. Each descriptor has limits on nesting and item count. The importer
//! reports an error if the comp list is unreadable. It warns and keeps the layer as stored when the
//! selected comp's settings are unreadable or its recorded move exceeds the coordinate range.

use super::psdread::{Reader, resource};
use super::psdslices::{Value, descriptor, field, number};
use super::psdsource::PsdSource;

/// The image resource that holds the layer comps.
const COMPS: u16 = 1065;

/// The most values one descriptor holds, nested ones included.
const MAX_VALUES: usize = 200_000;

/// The most comps one file lists.
const MAX_COMPS: usize = 10_000;

/// One layer comp a file lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerComp {
    /// The number the file gives it.
    pub id: i64,
    /// Its name.
    pub name: String,
    /// Its comment (empty when it has none).
    pub comment: String,
    /// Whether it records which layers show.
    pub visibility: bool,
    /// Whether it records the layers' positions.
    pub position: bool,
    /// Whether it records the layers' appearance.
    pub appearance: bool,
}

/// The layer comp `layerComp` names: its id, or its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompChoice {
    /// The comp with this [`LayerComp::id`].
    Id(i64),
    /// The comp with this [`LayerComp::name`].
    Name(String),
}

/// One layer's settings for the selected comp.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Settings {
    /// Shown (`true`) or hidden.
    pub(super) visible: Option<bool>,
    /// The move, in pixels: right and down.
    pub(super) offset: Option<(i64, i64)>,
    /// Opacity and fill opacity, 0..1.
    pub(super) opacity: Option<f32>,
    pub(super) fill: Option<f32>,
    /// The blend mode, as the key a layer record stores.
    pub(super) blend: Option<[u8; 4]>,
    /// The knockout byte a layer record stores.
    pub(super) knockout: Option<u8>,
    /// Whether it holds layer effects (`Lefx`), which aren't applied.
    pub(super) effects: bool,
    /// Whether it picks an internal layer comp for a placed layer.
    pub(super) placed_layer_comp: bool,
}

/// The layer comps a PSD or PSB file lists, in its order: none when it stores no resource 1065. An
/// error when the file isn't a PSD or PSB file or its comps can't be read.
pub fn comps<'a>(file: impl Into<PsdSource<'a>>) -> Result<Vec<LayerComp>, String> {
    let file = file.into();
    let Some(data) = resource(&file.header()?.resources, COMPS)? else { return Ok(vec![]) };
    let unread = "the layer comps can't be read";
    let d = versioned(data).ok_or(unread)?;
    let Some(Value::List(list)) = field(&d, "list") else { return Err(unread.into()) };
    if list.len() > MAX_COMPS {
        return Err(format!("the file has {} layer comps, more than the {MAX_COMPS} read", list.len()));
    }
    let mut out = vec![];
    for c in list {
        let Value::Object(c) = c else { return Err(unread.into()) };
        let id = number(field(c, "compID")).ok_or(unread)?;
        let text = |k: &str| match field(c, k) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        };
        let captured = number(field(c, "capturedInfo")).unwrap_or(0);
        out.push(LayerComp {
            id,
            name: text("Nm  "),
            comment: text("comment"),
            visibility: captured & 1 != 0,
            position: captured & 2 != 0,
            appearance: captured & 4 != 0,
        });
    }
    Ok(out)
}

/// The comp of a PSD or PSB file that `choice` names (by id, or the first by name); `None` when no
/// comp is asked for. An error when the file lists no such comp.
pub fn chosen<'a>(file: impl Into<PsdSource<'a>>, choice: Option<&CompChoice>) -> Result<Option<LayerComp>, String> {
    let Some(choice) = choice else { return Ok(None) };
    let list = comps(file)?;
    let found = list.into_iter().find(|c| match choice {
        CompChoice::Id(id) => c.id == *id,
        CompChoice::Name(name) => c.name == *name,
    });
    match (found, choice) {
        (Some(c), _) => Ok(Some(c)),
        (None, CompChoice::Id(id)) => Err(format!("the file has no layer comp with id {id}")),
        (None, CompChoice::Name(name)) => Err(format!("the file has no layer comp named `{name}`")),
    }
}

/// A version (16), then a descriptor; `None` when it can't be read.
fn versioned(data: &[u8]) -> Option<Vec<(String, Value)>> {
    let mut r = Reader::new(data);
    if r.u32().ok()? != 16 {
        return None;
    }
    let mut budget = MAX_VALUES;
    descriptor(&mut r, 0, &mut budget).ok()
}

/// A layer's settings for `comp`, from its `shmd` block. Returns `Ok(None)` when the block
/// has no `cmls` item or all entries list only other comps. Returns an error when the block,
/// the item or the selected entry can't be read, or an unreadable list could name the comp.
pub(super) fn layer_settings(data: &[u8], comp: &LayerComp) -> Result<Option<Settings>, ()> {
    let mut r = Reader::new(data);
    let count = r.u32().map_err(|_| ())?;
    for _ in 0..count {
        let (_, key, _, item) =
            (r.array::<4>().map_err(|_| ())?, r.array::<4>().map_err(|_| ())?, r.take(4).map_err(|_| ())?, r.section(false).map_err(|_| ())?);
        if &key == b"cmls" {
            let d = versioned(item).ok_or(())?;
            let Some(Value::List(list)) = field(&d, "layerSettings") else { return Err(()) };
            let mut unread = false;
            for entry in list {
                let Value::Object(entry) = entry else {
                    unread = true;
                    continue;
                };
                let Some(Value::List(ids)) = field(entry, "compList") else {
                    unread = true;
                    continue;
                };
                match ids.iter().try_fold(false, |found, id| Some(number(Some(id))? == comp.id || found)) {
                    Some(true) => return settings(entry, comp).map(Some),
                    Some(false) => {}
                    None => unread = true,
                }
            }
            return if unread { Err(()) } else { Ok(None) };
        }
    }
    Ok(None)
}

/// Reads the fields the chosen comp records in the selected entry.
fn settings(entry: &[(String, Value)], comp: &LayerComp) -> Result<Settings, ()> {
    let mut settings = Settings::default();
    if comp.visibility {
        settings.visible = match field(entry, "enab") {
            Some(Value::Bool(on)) => Some(*on),
            None => None,
            _ => return Err(()),
        };
    }
    if comp.position {
        settings.offset = match field(entry, "Ofst") {
            Some(Value::Object(o)) => Some((number(field(o, "Hrzn")).ok_or(())?, number(field(o, "Vrtc")).ok_or(())?)),
            None => None,
            _ => return Err(()),
        };
    }
    if !comp.appearance {
        return Ok(settings);
    }
    let blend_options = match field(entry, "blendOptions") {
        Some(Value::Object(o)) => o.as_slice(),
        None => &[],
        _ => return Err(()),
    };
    let percent = |key| match field(blend_options, key) {
        Some(Value::Double(p)) if p.is_finite() => Ok(Some((*p / 100.0).clamp(0.0, 1.0) as f32)),
        Some(Value::Long(p)) => Ok(Some((f64::from(*p) / 100.0).clamp(0.0, 1.0) as f32)),
        None => Ok(None),
        _ => Err(()),
    };
    settings.blend = match field(blend_options, "Md  ") {
        Some(Value::Enum(_, mode)) => Some(blend_key(mode).ok_or(())?),
        None => None,
        _ => return Err(()),
    };
    settings.knockout = match field(blend_options, "knockout") {
        Some(Value::Enum(_, value)) => match value.as_str() {
            "none" => Some(0),
            "shallow" => Some(1),
            "deep" => Some(2),
            _ => return Err(()),
        },
        None => None,
        _ => return Err(()),
    };
    settings.effects = match field(entry, "Lefx") {
        Some(Value::Object(fx)) => effects_on(fx),
        _ => false,
    };
    settings.placed_layer_comp = match field(entry, "layerSpecific") {
        Some(Value::Object(layer)) => {
            matches!(field(layer, "placedLayerSettings"), Some(Value::Object(placed)) if field(placed, "placedLayerCompID").is_some())
        }
        _ => false,
    };
    settings.opacity = percent("Opct")?;
    settings.fill = percent("fillOpacity")?;
    Ok(settings)
}

/// Does a layer effects descriptor have its master switch on (or no switch) and an effect switched
/// on (`enab`), as ag-psd reads them?
fn effects_on(fx: &[(String, Value)]) -> bool {
    fn enabled(v: &Value) -> bool {
        match v {
            Value::Object(o) => matches!(field(o, "enab"), Some(Value::Bool(true))),
            Value::List(items) => items.iter().any(enabled),
            _ => false,
        }
    }
    !matches!(field(fx, "masterFXSwitch"), Some(Value::Bool(false))) && fx.iter().any(|(_, v)| enabled(v))
}

/// The layer record key of a blend mode a descriptor names (`BlnM`), as ag-psd maps them; `None`
/// for one it doesn't name.
fn blend_key(mode: &str) -> Option<[u8; 4]> {
    let key: &[u8; 4] = match mode {
        "Nrml" => b"norm",
        "Dslv" => b"diss",
        "Drkn" => b"dark",
        "Mltp" => b"mul ",
        "CBrn" => b"idiv",
        "linearBurn" => b"lbrn",
        "darkerColor" => b"dkCl",
        "Lghn" => b"lite",
        "Scrn" => b"scrn",
        "CDdg" => b"div ",
        "linearDodge" => b"lddg",
        "lighterColor" => b"lgCl",
        "Ovrl" => b"over",
        "SftL" => b"sLit",
        "HrdL" => b"hLit",
        "vividLight" => b"vLit",
        "linearLight" => b"lLit",
        "pinLight" => b"pLit",
        "hardMix" => b"hMix",
        "Dfrn" => b"diff",
        "Xclu" => b"smud",
        "blendSubtraction" => b"fsub",
        "blendDivide" => b"fdiv",
        "H   " => b"hue ",
        "Strt" => b"sat ",
        "Clr " => b"colr",
        "Lmns" => b"lum ",
        "passThrough" => b"pass",
        _ => return None,
    };
    Some(*key)
}
