# Preference for the Width tool's start arrow

The triangle the Width tool shows where a closed path's width profile starts (`width-profile-start-handle.md`) now appears only with Preferences › Selection & Anchor Display › Show a Start Arrow with the Width Tool (`widthToolStartArrow`), VectorCraft's own preference, off by default. With it off, the tool does not draw the triangle and a press or drag at its place does not move the start. A start already set keeps drawing as it was set, and `stroke.widthProfile.setStart` sets it whether the preference is on or off.
