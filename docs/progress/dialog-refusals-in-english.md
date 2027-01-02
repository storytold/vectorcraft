# Why a dialog's OK was refused

Many dialogs stay open until the app has done what OK asks for. When the app cannot do it, for example because the document was reverted or another document is the active one, the dialog shows the reason in the language of the interface. `ui.dialog.confirm` and `ui.dialog.set` with an action reply with the same reason in English in every language, so an agent or a script can compare the text.

This holds for the dialogs that run a command on OK, for the dialogs that check their answer themselves, such as Print, Import PDF, Kinsoku Sets, Mojikumi Sets, Artboard Options and Width Point Edit, and for Preferences with its option dialogs. A reason that also goes to the status bar is kept in English there and shown in the language of the interface.

Graph Data stays open after Apply. When the graph cannot take the cells, for example because it was deleted, the sheet shows the reason until the next Apply, and the reply gives the reason in English.

The export options of a plug-in close on OK also when their drawing was reverted or closed. Nothing is exported then, the reply is no error, and the status bar gives the reason.

Kinsoku Sets and Mojikumi Sets close when their document is closed, and the reply then says that the dialog closed.

A few dialogs, such as the 3D dialogs, check a confirm from `ui.dialog.confirm` before the app gets their OK. When they refuse it, the reply has the reason in English, and the dialog does not show it.

When a field holds no value that the dialog can use, such as an incomplete spacing in Mojikumi Sets, the app gets no OK. The dialog shows what is missing, and the reply says only that the dialog refuses OK.

A question that has only buttons, such as whether to replace a file, closes when a button is pressed. When the app cannot do what the button asks for after that, the status bar shows the reason.
