# Position of type in version 11 to 13 .ai files

Type on layers, in opacity masks and in pattern tiles now opens where the file puts it when the artboard was resized or moved after the file was made. The importer places it by the `/RulerOrigin` of the text document, and uses the template box only when that entry is missing or can't be used. Type in symbols still uses the template box.

The text document's data, the end of that data and its `/RulerOrigin` come from one section of the file. A section with only text that was never updated is passed over. Data between two sections isn't read, nor is data with no end in its own section.
