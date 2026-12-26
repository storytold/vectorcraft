# Width tool and anchor point switches in the Control bar

While the Width tool is active, the Control bar has a Start Arrow switch for Show a Start Arrow with the Width Tool (`widthToolStartArrow`). The Preferences window no longer has a row for it. A search there for the setting, and its result in the Command Palette, lead to the switch: `tool.options {tool: "width"}`, which a double-click on the tool's button also runs, selects the tool, turns on the Control bar and its Tool Options group, and shows the bars that Tab or Full Screen Mode hides. It is an error without a document in view and in Presentation Mode, where the Control bar can't show the switch; the button that the Preferences search lists is disabled there. The button is also disabled while the window holds changes to apply, and its help line then says to choose Apply or Cancel first. A narrow bar keeps the switch while groups such as Fill and Stroke leave.

While anchor points are selected, the Control bar has an Interpolate switch for Interpolate Control Points When Moving Anchors (`interpolateControlPoints`), after the anchor buttons. General in the Preferences window keeps its row. A narrow bar leaves the switch's label out first, and the switch before the anchor buttons.

The defaults, the saved values, `prefs.get`, `prefs.set` and `prefs.reset` are unchanged.
