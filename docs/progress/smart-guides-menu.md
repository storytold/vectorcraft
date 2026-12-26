# Smart Guides menu

The Control bar and the status bar have a **Smart Guides** menu beside Snapping, and View › Smart Guides is a submenu with the same rows. The Smart Guides switch is first and keeps its shortcut. The choices follow under Guides, Highlights and Labels, Angles and Snapping, with a separator before each heading. The last row, Smart Guides Preferences…, opens Preferences at Smart Guides, which keeps every row it had. In a bar too narrow for both menus, the Smart Guides menu is left out before the Snapping menu. A row of either bar menu shows its command's current keyboard shortcut. Preferences › User Interface › Panels and Tools › Hide Snapping Controls in the Status Bar also hides the status bar's Smart Guides menu.

Each choice has a command that flips its preference, so it can take a keyboard shortcut or a place in a custom toolbar. Turning a choice on leaves Smart Guides as they are; a choice that has no effect while Smart Guides is off says so in its tooltip.

Construction Guide Angles, under Construction Guides, is a submenu of the six sets of angles with a check on the one in use. It is dimmed while Construction Guides is off. The command `view.smartGuides.constructionAngles` sets the angles, and from the Command Palette or a toolbar button it asks for the set. While Construction Guides is off, the palette, a toolbar button, a shortcut and `invoke_menu` say to turn it on first and leave the set as it is.

View › Snapping and the Snapping menus have Allow Snapping (`view.allowSnapping`, which can take a keyboard shortcut) and, under Snapping Scope, Snap Only to the Active Artboard and Snap Only Inside the Isolated Group. After Pixel Snapping Options… they have Snap to Glyph Options…, which opens the dialog that Preferences › Smart Guides also opens. `invoke_menu` of either row's command without params opens its dialog too. Turning Allow Snapping off suspends Smart Guides as well as the snapping modes. Alignment Guides and the Smart Guides switch are in the Smart Guides menus.

With the Rotate tool, the Control bar shows Angle Ticks and Level Guides buttons for Angle Ticks While Rotating and Level Guides While Rotating.
