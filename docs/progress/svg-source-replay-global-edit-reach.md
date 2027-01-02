When Global Edit was on while an SVG Source edit was recorded, replaying it returns an error and leaves the art
unchanged if Global Edit changes or removes a path that it left unchanged in the recording, such as a matching object
added after the recording or the route of a connector bound to a matching object. The recording keeps every path that
Global Edit changed or removed, including connector routes that follow a matching object.
