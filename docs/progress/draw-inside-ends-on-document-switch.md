Draw Inside turns into Draw Normal when another document becomes current, so new art in that document no longer goes inside an unrelated object that has the same id.
Draw Inside comes back on the same object when its document is current again, unless a drawing mode was picked meanwhile or the object was deleted. Reverting the current document ends Draw Inside. Draw Behind stays on.
