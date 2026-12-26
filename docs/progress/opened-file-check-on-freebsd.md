# Opened plug-in and font files are checked on FreeBSD too

Under automation read roots and in a script's commands, a plug-in file is checked again by its real path once it is open,
and so are the font files `text.findFontFiles` and `text.addFontFiles` read. FreeBSD and other Unix systems besides Linux,
Android and Apple platforms used to skip this check. There the file's path is now looked up again once the file is open:
its real path is walked from the root folder without following a link, and must lead to the open file. When it leads to
another file, or to none, the file is not read. Without read roots, outside a script, the file loads as before.
