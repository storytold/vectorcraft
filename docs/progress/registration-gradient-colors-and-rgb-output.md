# Colors of Registration gradients in EPS files, and CMYK stops in RGB PDF output

An EPS file at Level 3 writes a gradient between [Registration] and a spot ink in a DeviceN space of the process inks and every spot ink of the
document. Each stretch between neighboring stops can leave out a different ink. If the stops other than Registration in each stretch leave out a
common ink, 50% Registration shows as 50% of each process ink without plates, and a mix of Registration and a spot ink shows the amounts of both.
A stretch between two Registration stops also qualifies. If any stretch's other stops together print every ink, the preview adds the inks across
the whole gradient. The export warns once that Registration looks darker without plates. The plates keep the correct tints.
Pairs at the same written offset have no stretch between them. Stepped fills extend each end color beyond the gradient, so the preview rule checks those colors too.
Pages that the output device separates skip the preview warning.
(PostScript Language Reference, third edition, 4.8.4, describes DeviceN color spaces and their tint transforms.)

When the Output settings of a PDF export convert colors to RGB, a gradient or gradient mesh that mixes a spot color with CMYK colors
keeps those colors in CMYK, so each ink keeps its plate. The export now warns about it. The process plates that a spot stop prints with its tint
stay in CMYK too, with the same warning. Gray stops and Registration stops do not cause the warning, because the export does not convert a gray or a
Registration color to RGB anywhere. These are VectorCraft's own rules.

EPS tests in `crates/eps/src` cover the per-stretch rule, the warning count, and the process-named swatch's plates.

- `tests::a_registration_gradient_shows_the_mix_of_its_stops_without_plates`
- `a_registration_stop_between_cmyk_and_a_spot_keeps_its_color_without_plates`
- `a_hard_stop_beside_registration_keeps_its_color_without_plates`
- `a_mix_with_every_ink_beside_registration_shows_all_of_its_inks`
- `a_stop_with_every_ink_beside_registration_shows_all_of_its_inks`
- `a_last_stop_with_every_ink_at_a_shared_offset_warns_without_plates`
- `a_registration_gradient_to_a_process_named_swatch_keeps_every_plate`

PDF tests in `crates/pdf/src` cover plate coverage with an RGB destination.

- `tests::output::spot_gradients_to_cmyk_stops_keep_the_inks_with_an_rgb_destination`
- `the_process_plates_of_a_spot_stop_stay_with_an_rgb_destination`
- `tests::mesh_export::a_spot_mesh_with_a_cmyk_point_keeps_its_inks_with_an_rgb_destination`
