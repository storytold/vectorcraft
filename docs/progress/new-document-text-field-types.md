# New Document text field types

The hosted New Document form refuses supplied non-string `name` and `basedOn`
values rather than silently replacing them with defaults. Omitted values still
use their existing defaults, and valid strings keep their exact value.

The regression tests exercise the actual hosted form setter with invalid values,
checking that a refused edit leaves the form unchanged, alongside omitted-field
and valid-string controls.
