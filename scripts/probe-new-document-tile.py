from pathlib import Path
import json
import subprocess

meta=json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1"]))
def src(package, file):
    p=next(p for p in meta["packages"] if p["name"]==package)
    return Path(p["manifest_path"]).parent/file

def after(path, target, code):
    text=path.read_text()
    assert text.count(target)==1, (path,target,text.count(target))
    path.write_text(text.replace(target, target+"\n"+code))

after(src("craft-ui-patterns","src/patterns/form_dialogs/new_document/cards.rs"),
      "let look = Env::of(ui).get::<PresetCardLook>();",
      'eprintln!("VC_TILE actual dialog look={look:?}");')
after(src("craft-ui-widgets","src/tile_grid/tile.rs"),
      "fn style(cx: &StyleCx<'_>, key: TileStyleKey) -> TileStyle {",
      'if key.card { eprintln!("VC_TILE style card={:?} actions={:?} baked scrim={:?}",key.card_text,key.action_place,cx.color(cx.tokens.color.surface.scrim.faded(Opacity::TINT)).egui()); }')
after(src("craft-ui-contract","src/primitives/draw.rs"),
      "let fill = state.resolve(&look.fill);",
      'if (rect.width()-140.0).abs()<3.0 && (rect.height()-131.0).abs()<3.0 { eprintln!("VC_TILE surface rect={rect:?} state={state:?} fill={:?}",fill.egui()); }')
subprocess.run(["cargo","test","--locked","-p","vectorcraft-ui-egui","--lib","resting_preset_cards_stand_on_a_tile","--","--nocapture"],check=True)
