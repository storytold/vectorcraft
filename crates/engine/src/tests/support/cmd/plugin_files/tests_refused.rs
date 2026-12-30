fn refused(s: &Session, path: &Path) -> Option<PickError> {
    s.open_plugin_file(path).err()
}
