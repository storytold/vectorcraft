# Notes on replaced objects and graph highlights in .ai and EPS

When an `.ai` or EPS file opens in its layers and one of its objects comes in as the page's art, that art keeps the object's note, Show Center setting, URL and tags. Objects inside a replaced group that the page's art stands for lose their own notes, as the art doesn't tell them apart.

When the columns of a graph series share a radial gradient whose highlight lies at the edge of its circle or ellipse, the highlight that the opened graph keeps for the series is inside the edge on each column whose own highlight is inside. Before, the next change to the graph's data could move the highlight past the edge by up to 0.01 point, or by up to a ten-thousandth of the column's longer side when that is more, and the graph was then saved as plain art.

Saving a live graph as `.ai` no longer warns that a gradient will follow its marks differently because of a mark at most 0.0001 units thick in the file's coordinates, when the marks still show the same gradient once the file has rounded their numbers.
