//! The Learn panel's tutorials, VectorCraft's own short lessons, grouped by skill. The English source text
//! is stable for command results; the interface translates it where it is drawn.

/// One step of a tutorial: what to do, and the tool it chooses or the command it runs, if any.
pub struct Step {
    /// The step as the panel shows it. In a step that names a tool, the tool's name is in square
    /// brackets, and the panel draws it as a link that shows where the tool is.
    pub text: &'static str,
    /// A tool id ([`vectorcraft_tools::catalog::tool_info`]) the step names.
    pub tool: Option<&'static str>,
    /// A command id the step names.
    pub command: Option<&'static str>,
}

impl Step {
    /// The text before the tool's name, the name, and the text after it; none for a step that
    /// names no tool or has no bracketed name.
    pub fn tool_name(&self) -> Option<(&'static str, &'static str, &'static str)> {
        self.tool?;
        Self::link_parts(self.text)
    }

    /// Split a tool link in a source or translated sentence, keeping the translator's word order.
    fn link_parts(text: &str) -> Option<(&str, &str, &str)> {
        let (before, rest) = text.split_once('[')?;
        let (name, after) = rest.split_once(']')?;
        (!name.is_empty()).then_some((before, name, after))
    }

    /// Display the sentence in the active language. An incomplete translation must keep the tool link available.
    pub fn shown(&self) -> &'static str {
        let text = tl!(self.text);
        if self.tool.is_some() && Self::link_parts(text).is_none() { self.text } else { text }
    }

    /// The tool link in the displayed sentence.
    pub fn shown_tool_name(&self) -> Option<(&'static str, &'static str, &'static str)> {
        self.tool?;
        Self::link_parts(self.shown()).or_else(|| self.tool_name())
    }

    /// The English command payload without the brackets around the tool's name.
    pub fn plain(&self) -> String {
        self.text.replace(['[', ']'], "")
    }

    /// The displayed text without the brackets around the tool's name, for accessible checkbox labels.
    pub fn shown_plain(&self) -> String {
        self.shown().replace(['[', ']'], "")
    }
}

/// A tutorial: an id for `learn.show`, its title and its numbered steps.
pub struct Tutorial {
    /// The id `learn.show` takes.
    pub id: &'static str,
    /// The title in English.
    pub title: &'static str,
    /// The numbered steps.
    pub steps: &'static [Step],
}

/// A skill and its tutorials, in the order the panel lists them.
pub struct Skill {
    /// The skill's id.
    pub id: &'static str,
    /// The title in English.
    pub title: &'static str,
    /// The tutorials, in the order the panel lists them.
    pub tutorials: &'static [Tutorial],
}

/// A step that names no tool or command.
const fn say(text: &'static str) -> Step {
    Step { text, tool: None, command: None }
}

/// A step that uses tool `id`, whose name `text` holds in square brackets.
const fn tool(text: &'static str, id: &'static str) -> Step {
    Step { text, tool: Some(id), command: None }
}

/// A step that runs command `id`.
const fn command(text: &'static str, id: &'static str) -> Step {
    Step { text, tool: None, command: Some(id) }
}

/// Every skill, in the order the Skills tab lists them.
pub const SKILLS: &[Skill] = &[
    Skill {
        id: "essentials",
        title: tl_later!("Best of VectorCraft"),
        tutorials: &[
            Tutorial {
                id: "draw-and-color",
                title: tl_later!("Draw and color a shape"),
                steps: &[
                    tool(tl_later!("Choose the [Rectangle tool] in the toolbar."), "rectangle"),
                    say(tl_later!("Drag on the artboard to draw a rectangle.")),
                    say(tl_later!("With the rectangle still selected, click a color in the Swatches panel to fill it.")),
                    command(tl_later!("Click the Stroke box under the tools, then click another swatch to color the outline."), "paint.toggleActive"),
                ],
            },
            Tutorial {
                id: "combine-shapes",
                title: tl_later!("Combine shapes into one"),
                steps: &[
                    tool(tl_later!("Choose the [Ellipse tool] and draw two circles that overlap."), "ellipse"),
                    tool(tl_later!("Choose the [Selection tool] and drag across both circles to select them."), "selection"),
                    tool(tl_later!("Choose the [Shape Builder tool] and drag across the parts you want to merge."), "shapeBuilder"),
                ],
            },
            Tutorial {
                id: "add-headline",
                title: tl_later!("Add a headline"),
                steps: &[
                    tool(tl_later!("Choose the [Type tool] and click on the artboard."), "type"),
                    say(tl_later!("Type a few words, then press Escape to finish.")),
                    say(tl_later!("Pick a font and a size in the Character panel.")),
                ],
            },
        ],
    },
    Skill {
        id: "draw",
        title: tl_later!("Draw and build"),
        tutorials: &[
            Tutorial {
                id: "pen-paths",
                title: tl_later!("Draw paths with the Pen"),
                steps: &[
                    tool(tl_later!("Choose the [Pen tool]."), "pen"),
                    say(tl_later!("Click to place corner points, or drag to pull out a curve.")),
                    say(tl_later!("Click the first point again to close the shape, or press Enter to leave it open.")),
                ],
            },
            Tutorial {
                id: "smooth-curves",
                title: tl_later!("Draw smooth curves"),
                steps: &[
                    tool(tl_later!("Choose the [Curvature tool]."), "curvature"),
                    say(tl_later!("Click to place points: the path bends smoothly through each one.")),
                    tool(tl_later!("Choose the [Direct Selection tool] and drag a point to reshape the curve."), "directSelection"),
                ],
            },
            Tutorial {
                id: "pencil-sketch",
                title: tl_later!("Sketch with the Pencil"),
                steps: &[
                    tool(tl_later!("Choose the [Pencil tool]."), "pencil"),
                    say(tl_later!("Drag to draw a freehand line.")),
                    tool(tl_later!("Choose the [Smooth tool] and drag along the line to even it out."), "smooth"),
                ],
            },
        ],
    },
    Skill {
        id: "color",
        title: tl_later!("Apply color"),
        tutorials: &[
            Tutorial {
                id: "fill-and-stroke",
                title: tl_later!("Fill and stroke"),
                steps: &[
                    tool(tl_later!("Select an object with the [Selection tool]."), "selection"),
                    say(tl_later!("Click the Fill box under the tools, then pick a color in the Color panel.")),
                    command(tl_later!("Click the double arrow beside the boxes to swap the fill and the stroke."), "paint.swap"),
                ],
            },
            Tutorial {
                id: "gradient",
                title: tl_later!("Add a gradient"),
                steps: &[
                    tool(tl_later!("Select an object with the [Selection tool]."), "selection"),
                    tool(tl_later!("Choose the [Gradient tool] and click the object to give it a gradient."), "gradient"),
                    say(tl_later!("Drag across the object to set the gradient's direction and length.")),
                ],
            },
            Tutorial {
                id: "copy-colors",
                title: tl_later!("Copy colors from other art"),
                steps: &[
                    tool(tl_later!("Select the object to color with the [Selection tool]."), "selection"),
                    tool(tl_later!("Choose the [Eyedropper tool] and click the art whose colors you want."), "eyedropper"),
                ],
            },
        ],
    },
    Skill {
        id: "type",
        title: tl_later!("Set type"),
        tutorials: &[
            Tutorial {
                id: "area-type",
                title: tl_later!("Flow text into a shape"),
                steps: &[
                    tool(tl_later!("Draw a rectangle for the text to fill with the [Rectangle tool]."), "rectangle"),
                    tool(tl_later!("Choose the [Area Type tool] and click the rectangle's edge."), "areaType"),
                    say(tl_later!("Type or paste your text: it wraps inside the shape.")),
                ],
            },
            Tutorial {
                id: "type-on-path",
                title: tl_later!("Type along a path"),
                steps: &[
                    tool(tl_later!("Draw a curved path with the [Pen tool]."), "pen"),
                    tool(tl_later!("Choose the [Type on a Path tool] and click the path."), "typeOnPath"),
                    say(tl_later!("Type your text: it follows the path.")),
                ],
            },
            Tutorial {
                id: "outline-type",
                title: tl_later!("Turn type into shapes"),
                steps: &[
                    tool(tl_later!("Select a text object with the [Selection tool]."), "selection"),
                    command(tl_later!("Choose Type › Create Outlines to turn its letters into paths."), "type.createOutlines"),
                ],
            },
        ],
    },
];

/// The skill whose id is `id`.
pub fn skill(id: &str) -> Option<&'static Skill> {
    SKILLS.iter().find(|s| s.id == id)
}

/// The tutorial whose id is `id`, with its skill.
pub fn tutorial(id: &str) -> Option<(&'static Skill, &'static Tutorial)> {
    SKILLS.iter().find_map(|s| s.tutorials.iter().find(|t| t.id == id).map(|t| (s, t)))
}

/// The tutorial after the one whose id is `id` in the same skill; none for a skill's last tutorial.
pub fn next(id: &str) -> Option<&'static Tutorial> {
    let (skill, _) = tutorial(id)?;
    let at = skill.tutorials.iter().position(|t| t.id == id)?;
    skill.tutorials.get(at + 1)
}
