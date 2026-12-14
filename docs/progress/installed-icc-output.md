Proof rendering uses one resolved source and device context per frame.
PDF output uses the image's ICC profile when converting tagged samples before removing the profile. It keeps samples that already match the destination and reports required conversions it cannot perform.
