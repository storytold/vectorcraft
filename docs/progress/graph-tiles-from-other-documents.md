# Pattern tiles that hold graphs, from another document or a library

A pasted pattern, or a pattern from a library, whose tile holds a graph uses a pattern of the document only when the graph draws with the same graph design in both. When the document has a design of that name with other art, the incoming tile is drawn with the document's design and gets a name of its own, such as "Chart tile 2". Pasting it again uses that tile. A paste within one document always uses the document's own tile. These are VectorCraft's own rules. Graph designs are described in [Reuse graph designs](https://helpx.adobe.com/illustrator/desktop/automate-visualize-data/visualize-data/reuse-graph-designs.html).

Type in an added symbol that wraps around a graph takes the outline of the graph as the document's design draws it. Symbols added from a symbol library draw their graphs with the document's design too.

Tests: `a_tile_with_a_graph_is_not_reused_when_its_design_differs_here`, `a_tile_with_a_graph_is_reused_when_its_design_is_the_same_here`, `a_paste_within_one_document_reuses_a_tile_with_a_graph` and `an_added_symbols_type_wraps_around_its_graph_drawn_with_the_documents_design` in `crates/engine/src/tests/library_type.rs`.
