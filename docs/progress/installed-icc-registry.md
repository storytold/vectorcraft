The color registry discovers supported RGB and CMYK ICC profiles in configured folders. It keeps the bytes of profiles in use and retries missing active document assignments.
Equivalent color contexts reuse proof lookup tables, and scan warnings keep file details separate from the translated message.
On Windows, each scan makes at most 2,000 file identity probes and reports when it reaches that limit.
Document assignments can use one color model while retaining the working profile for the other.
