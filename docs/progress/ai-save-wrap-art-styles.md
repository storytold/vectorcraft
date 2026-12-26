# Area type around objects with several fills and strokes in .ai and EPS

The editing data for other apps now keeps area type as type when it wraps around a path or compound path with a translucent solid fill and a stroke, several solid fills or strokes, or a hidden second one. Such an object is stored as one outline with its fills and strokes, and reopening the file wraps the type around that outline again. Type around an object that the data stores as separate paths is still written as outlines, with the same warning.
