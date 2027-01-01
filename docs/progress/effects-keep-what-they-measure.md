- A fill or stroke that is set to overprint and draws nothing, at 0% opacity or in a gradient whose stops are
  all clear, is not written as overprinting, also in type. A print job or a flattened copy of such a document
  converts its colors as one without overprinting does. Brush art on such a gradient stroke has colors of its
  own and still overprints. Tests: `flattening_gets_the_answer_of_a_job_with_overprinting_rows_that_paint_nothing`
  and `flattening_gets_the_answer_of_a_job_with_overprinting_type_that_paints_nothing` in
  `crates/pdf/src/tests/printadvanced.rs`.
