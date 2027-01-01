# Smart Connectors: around shapes when drawing

A new elbow or rounded elbow connector that would cross a shape is drawn with waypoints that take it around the
shapes it joins and the visible shapes in its way, where a way is found: the 32 shapes nearest the ends are looked at, and where no way around them is found the plain route is drawn, which can cross a shape (see `docs/smart-connectors.md`). The Smart Connector tool has a Route Around Shapes option, off until
it is turned on, and `connector.create` takes `around`. The way around is found once, when the connector is drawn, and kept
as ordinary waypoints: moving the connected shapes does not look for a new way around.
