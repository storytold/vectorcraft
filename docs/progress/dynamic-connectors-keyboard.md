# Smart Connectors: the handles by keyboard

Each handle of a selected smart connector (its start and end, its waypoints, the middle of each leg of an elbow, the
plus signs where a waypoint is offered, and a rounded elbow's corner radius widget) is a focus stop, a named button in
the accessibility tree. Tab and Shift+Tab go from one to the next, a press on a handle gives it the keyboard, and the
handle that has it is ringed.

On the focused handle the keys do what a drag of it does, each as one undo step:

- The arrow keys move it by the keyboard increment, ten times with Shift and a tenth with Cmd or Ctrl. A waypoint
  and an elbow's leg move exactly that far, without being drawn into line. A plus sign becomes a waypoint that far
  from it, which then has the keyboard. The corner radius widget makes the radius larger with Right and Up and
  smaller with Left and Down.
- An end moves freely. It attaches where a move brings it nearer to a port, an outline or a shape within the
  pointer's reach of it, and a move away from where it is attached lets go. The status bar, a live region, says
  whether the end is attached or free.
- Enter or Space on a plus sign makes a waypoint there.
- Delete or Backspace on a waypoint removes it, and the plus sign in its place has the keyboard. On any other handle
  it deletes the selection, as on the canvas.

This replaces the ring around the waypoint pressed last, which took Delete and the arrow keys without holding the
keyboard focus.

Not done: Escape is the framework's and was not checked to give the keyboard back to the canvas. The keys were
checked in a kittest test over the handles alone, not in the running app or with a screen reader.
