//! The names the checker looks for, each list with the public page it comes from, and the need each
//! feature sets. Only names are taken from these pages; no description or example is copied.

use crate::Need;

// The preprocessor directives, written `#name` or `//@name`:
// https://extendscript.docsforadobe.dev/extendscript-tools-features/preprocessor-directives/
// `#engine` is on page 321 of an earlier scripting reference:
// https://web.archive.org/web/20211230134545/https://www.adobe.com/content/dam/acom/en/devnet/illustrator/pdf/AICS2-JavaScriptGuide.pdf
pub(crate) const DIRECTIVES: &[&str] = &["engine", "include", "includepath", "script", "strict", "target", "targetengine"];

// The `$` object's environment and file functions:
// https://extendscript.docsforadobe.dev/extendscript-tools-features/dollar-object/
pub(crate) const DOLLAR: &str = "$";
pub(crate) const DOLLAR_ENV: &[&str] = &["getenv", "setenv"];
pub(crate) const DOLLAR_EVAL_FILE: &str = "evalFile";

// https://extendscript.docsforadobe.dev/extendscript-tools-features/user-notification-dialogs/
pub(crate) const NOTIFY: &[&str] = &["alert", "confirm", "prompt"];

// The global function. `$.localize` is a property of `$` (the Dollar object page above), so it is
// a `$` member:
// https://extendscript.docsforadobe.dev/extendscript-tools-features/localizing-extendscript-strings/
pub(crate) const LOCALIZE: &str = "localize";

// https://extendscript.docsforadobe.dev/extendscript-tools-features/specifying-measurement-values/
pub(crate) const UNIT_VALUE: &str = "UnitValue";

// File and Folder objects, their functions and their open modes:
// https://extendscript.docsforadobe.dev/file-system-access/file-object/
// https://extendscript.docsforadobe.dev/file-system-access/folder-object/
pub(crate) const FILE: &str = "File";
pub(crate) const FOLDER: &str = "Folder";
pub(crate) const FILE_READS: &[&str] = &["read", "readch", "readln"];
pub(crate) const FOLDER_READS: &[&str] = &["getFiles"];
pub(crate) const FILE_WRITES: &[&str] = &["write", "writeln", "remove", "rename", "copy", "createAlias", "create"];
/// The properties of a File object whose setting changes the file: its length, and its hidden and
/// read-only flags.
pub(crate) const FILE_SETTERS: &[&str] = &["length", "hidden", "readonly"];
pub(crate) const FILE_DIALOGS: &[&str] = &["openDialog", "saveDialog"];
pub(crate) const FOLDER_DIALOGS: &[&str] = &["selectDialog"];
pub(crate) const INSTANCE_DIALOGS: &[&str] = &["openDlg", "saveDlg", "selectDlg"];
/// The functions of a File object that a Folder object does not have.
pub(crate) const FILE_ONLY: &[&str] = &["open", "read", "readch", "readln", "write", "writeln", "copy", "createAlias", "openDlg", "saveDlg"];
pub(crate) const FOLDER_PLACES: &[&str] =
    &["appData", "appPackage", "commonFiles", "current", "desktop", "myDocuments", "startup", "system", "temp", "trash", "userData"];
/// The `Folder` place a script can assign.
pub(crate) const FOLDER_CURRENT: &str = "current";
pub(crate) const EXECUTE: &str = "execute";
pub(crate) const OPEN: &str = "open";
/// The open modes that write: write, append and edit.
pub(crate) const WRITE_MODES: &[&str] = &["w", "a", "e"];

// Windows and their types, and drawing:
// https://extendscript.docsforadobe.dev/user-interface-tools/window-object/
// https://extendscript.docsforadobe.dev/user-interface-tools/resource-specifications/
// https://extendscript.docsforadobe.dev/user-interface-tools/graphic-customization-objects/
pub(crate) const WINDOW: &str = "Window";
pub(crate) const ON_DRAW: &str = "onDraw";
pub(crate) const DRAWING: &[&str] = &["newPen", "newBrush"];

// https://extendscript.docsforadobe.dev/interapplication-communication/bridgetalk-message-object/
pub(crate) const BRIDGE_TALK: &str = "BridgeTalk";
// https://extendscript.docsforadobe.dev/external-communication/socket-object/
pub(crate) const SOCKET: &str = "Socket";
// https://extendscript.docsforadobe.dev/integrating-external-libraries/externalobject-object/
pub(crate) const EXTERNAL_OBJECT: &str = "ExternalObject";
/// These members come from the function itself or `Function.prototype` (ECMA-262 3rd edition, sections
/// 15.3.4 and 15.3.5.2, and `bind` from the 5th edition).
pub(crate) const EXTERNAL_CONSTRUCTOR_MEMBERS: &[&str] = &["call", "apply", "bind", "prototype"];
// The library that defines the XMP objects:
// https://extendscript.docsforadobe.dev/scripting-xmp/accessing-the-xmp-scripting-api/
pub(crate) const XMP_LIBRARY: &str = "lib:AdobeXMPScript"; // brand-ok: the library name scripts load
// https://extendscript.docsforadobe.dev/scripting-xmp/xmpscript-object-reference/
pub(crate) const XMP: &[&str] = &["XMPMeta", "XMPFile", "XMPUtils", "XMPConst", "XMPDateTime"];
/// The XMP objects VectorCraft's scripts have (`crates/js/src/xmp_classes.rs`), apart from `XMPFile`.
pub(crate) const XMP_LANGUAGE: &[&str] = &["XMPMeta", "XMPConst", "XMPDateTime"];
/// The XMP object that reads and writes files.
pub(crate) const XMP_FILE: &str = "XMPFile";
// https://extendscript.docsforadobe.dev/integrating-xml/the-xml-object/
pub(crate) const XML: &[&str] = &["XML", "XMLList"];
// The operators a script can define for its own classes:
// https://extendscript.docsforadobe.dev/extendscript-tools-features/operator-overloading/
pub(crate) const OPERATORS: &[&str] = &["+", "-", "*", "/", "%", "^", "<", "<=", "==", "<<", ">>", ">>>", "&", "|", "===", "~"];
// https://extendscript.docsforadobe.dev/extendscript-tools-features/extendscript-reflection-interface/
pub(crate) const REFLECT: &str = "reflect";

// The roots of the document model: https://ai-scripting.docsforadobe.dev/jsobjref/Application/
pub(crate) const DOM_ROOTS: [&str; 4] = ["app", "activeDocument", "documents", "selection"];

// Document methods that write the file they are given, or files in the folder they are given:
// https://ai-scripting.docsforadobe.dev/jsobjref/Document/ and
// https://www.indesignjs.de/indesignapi/illustrator/Document.html (exportForScreens)
pub(crate) const DOM_FILE_WRITES: &[&str] =
    &["exportFile", "exportVariables", "imageCapture", "saveAs", "exportForScreens", "exportPerspectiveGridPreset"];
// The document method that adds the perspective grid presets of a file to the saved ones, which are kept
// with the preferences. A call of any object's method with this name counts:
// https://web.archive.org/web/20160410101607/https://wwwimages.adobe.com/content/dam/Adobe/en/devnet/illustrator/sdk/CC2014/Illustrator%20Scripting%20Reference%20-%20JavaScript.pdf
pub(crate) const DOM_PRESET_IMPORT: &str = "importPerspectiveGridPreset";
// Application methods that read the file they are given: https://ai-scripting.docsforadobe.dev/jsobjref/Application/
pub(crate) const DOM_FILE_READS: &[&str] = &["open"];

// The document method that writes the file its options' `jobOptions.file` names, on the same page.
// It counts only when a member chain that ends with one of `DOM_DOCUMENTS` calls it.
pub(crate) const DOM_PRINT: &str = "print";

// The member chains that give a document, whole and as the chains are written (`[]` for an index,
// `()` for a call): https://ai-scripting.docsforadobe.dev/jsobjref/Application/ (`activeDocument`,
// `documents`, `open`) and https://ai-scripting.docsforadobe.dev/jsobjref/Documents/ (`add`, `addDocument`,
// `addDocumentNoUI`, `getByName`). `index` is not on that page; it comes from VectorCraft's own binding of
// the collection (`crates/engine/src/script/dom.rs`), which returns the document at a position or with a name.
pub(crate) const DOM_DOCUMENTS: &[&str] = &[
    "activeDocument",
    "app.activeDocument",
    "documents[]",
    "app.documents[]",
    "documents.add()",
    "app.documents.add()",
    "documents.addDocument()",
    "app.documents.addDocument()",
    "documents.addDocumentNoUI()",
    "app.documents.addDocumentNoUI()",
    "documents.getByName()",
    "app.documents.getByName()",
    "documents.index()",
    "app.documents.index()",
    "app.open()",
];

// Every collection inherits these Object.prototype members (ECMA-262 3rd edition, section 15.2.4).
pub(crate) const OBJECT_PROTOTYPE_MEMBERS: &[&str] =
    &["constructor", "toString", "toLocaleString", "valueOf", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable"];

// Each collection lists the members a string key names instead of looking up an item.
// https://ai-scripting.docsforadobe.dev/jsobjref/Documents/ and the corresponding collection
// pages list these properties and methods.
pub(crate) const DOM_COLLECTIONS: &[(&str, &[&str])] = &[
    ("artboards", &["add", "getActiveArtboardIndex", "getByName", "insert", "length", "parent", "remove", "setActiveArtboardIndex", "typename"]),
    ("characterStyles", &["add", "getByName", "index", "length", "parent", "removeAll", "typename"]),
    ("documents", &["add", "addDocument", "addDocumentNoUI", "getByName", "index", "length", "parent", "typename"]),
    ("groupItems", &["add", "createFromFile", "getByName", "index", "length", "parent", "removeAll", "typename"]),
    ("layers", &["add", "getByName", "index", "length", "parent", "removeAll", "typename"]),
    ("pageItems", &["getByName", "index", "length", "parent", "removeAll", "typename"]),
    ("paragraphStyles", &["add", "getByName", "index", "length", "parent", "removeAll", "typename"]),
    (
        "pathItems",
        &["add", "ellipse", "getByName", "index", "length", "parent", "polygon", "rectangle", "removeAll", "roundedRectangle", "star", "typename"],
    ),
    ("pathPoints", &["add", "index", "length", "parent", "removeAll", "typename"]),
    ("stories", &["index", "length", "parent", "typename"]),
    ("swatches", &["add", "getByName", "getSelected", "index", "length", "parent", "removeAll", "typename"]),
    ("symbols", &["add", "getByName", "index", "length", "parent", "removeAll", "typename"]),
    ("tags", &["add", "getByName", "index", "length", "parent", "removeAll", "typename"]),
    ("textFrames", &["add", "areaText", "getByName", "index", "length", "parent", "pathText", "pointText", "removeAll", "typename"]),
    ("views", &["index", "length", "parent", "typename"]),
];

// The save option of `Document.close` that saves the document to its own file:
// https://ai-scripting.docsforadobe.dev/jsobjref/Document/ and
// https://ai-scripting.docsforadobe.dev/jsobjref/scripting-constants/ (SaveOptions).
pub(crate) const SAVE_CHANGES: &str = "SAVECHANGES";
pub(crate) const SAVE_OPTIONS: &str = "SaveOptions";

// Application methods that page doesn't list, named in public forum posts:
// https://community.adobe.com/t5/illustrator-discussions/changes-in-cs6/td-p/4173362 (executeMenuCommand,
// doScript, loadAction, unloadAction) and
// https://community.adobe.com/t5/illustrator-discussions/what-s-new-in-illustrator-scripting-cc2020/m-p/10773439
// (selectTool).
pub(crate) const MENU_COMMAND: &str = "executeMenuCommand";
pub(crate) const ACTIONS: &[&str] = &["doScript", "loadAction", "unloadAction"];
pub(crate) const SELECT_TOOL: &str = "selectTool";
/// The application methods above, which the report lists as features, not as member chains.
pub(crate) const APP_METHODS: &[&str] = &["executeMenuCommand", "doScript", "loadAction", "unloadAction", "selectTool"];
/// Text an action set written out at run time holds.
pub(crate) const ACTION_TEXT: &str = "/actionCount";

/// Constructors of the language (ECMA-262 3rd edition, section 15, and the collections and binary
/// data of the 6th edition, sections 22.2 to 24.2) and of E4X (ECMA-357 2nd edition, section 13), and
/// the platform's own: `new` of these is no document-model type.
pub(crate) const CONSTRUCTORS: &[&str] = &[
    "Object",
    "Function",
    "Array",
    "String",
    "Boolean",
    "Number",
    "Date",
    "RegExp",
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "ArrayBuffer",
    "DataView",
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "Namespace",
    "QName",
    "XML",
    "XMLList",
    "File",
    "Folder",
    "Window",
    "Socket",
    "BridgeTalk",
    "ExternalObject",
    "UnitValue",
    "XMPMeta",
    "XMPFile",
    "XMPDateTime",
];

/// Declares [`FeatureId`] from its table: each platform feature a report can list, with its id and
/// the need it sets. The table is sorted by id, which is the order the report lists them in.
macro_rules! features {
    ($($variant:ident $id:literal $need:ident,)*) => {
        /// A platform feature a report can list ([`crate::Feature::id`] is its [`FeatureId::id`]).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub(crate) enum FeatureId {
            $($variant),*
        }

        impl FeatureId {
            #[cfg(test)]
            pub(crate) const ALL: &[FeatureId] = &[$(FeatureId::$variant),*];

            pub(crate) fn id(self) -> &'static str {
                match self {
                    $(FeatureId::$variant => $id),*
                }
            }

            /// The need the feature sets.
            pub(crate) fn need(self) -> Need {
                match self {
                    $(FeatureId::$variant => Need::$need),*
                }
            }
        }
    };
}

features! {
    Actions "actions" HostOnly,
    BridgeTalk "bridgeTalk" HostOnly,
    DirectiveInclude "directive.include" Language,
    DirectiveOther "directive.other" Language,
    DirectiveTarget "directive.target" Language,
    DirectiveTargetengine "directive.targetengine" Language,
    Dollar "dollar" Language,
    DollarEnv "dollar.env" Files,
    DollarEvalFile "dollar.evalFile" Files,
    DynamicCode "dynamicCode" Language,
    E4x "e4x" Language,
    ExternalObject "externalObject" HostOnly,
    ExternalObjectXmp "externalObject.xmp" Language,
    FileDialog "file.dialog" Files,
    FileExecute "file.execute" Files,
    FileObjects "file.objects" Files,
    FilePlaces "file.places" Files,
    FileRead "file.read" Files,
    FileWrite "file.write" Files,
    HostCheck "hostCheck" Language,
    Localize "localize" Language,
    MenuCommand "menuCommand" MenuCommands,
    Notify "notify" Language,
    OperatorOverloading "operatorOverloading" HostOnly,
    Preferences "preferences" Language,
    Reflection "reflection" Language,
    ScriptuiDialog "scriptui.dialog" Dialogs,
    ScriptuiDrawing "scriptui.drawing" Dialogs,
    ScriptuiPalette "scriptui.palette" Dialogs,
    ScriptuiWindow "scriptui.window" Dialogs,
    SelectTool "selectTool" Dom,
    Socket "socket" HostOnly,
    UnitValue "unitValue" Language,
    Xml "xml" Language,
    Xmp "xmp" Language,
    XmpFile "xmp.file" Files,
    XmpOther "xmp.other" HostOnly,
}
