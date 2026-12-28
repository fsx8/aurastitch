import React from "react";

const KEY = "aurastitch.pictureWindow";

function openedLast(): boolean {
  try {
    return localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
}

/** True from the start until the preferences are read, if the last start had
 * the Picture window. Without it the panels would show for a moment. */
export function useOpening(known: boolean, on: boolean): boolean {
  const [last] = React.useState(openedLast);
  React.useEffect(() => {
    if (!known) return;
    try {
      localStorage.setItem(KEY, on ? "1" : "0");
    } catch {
      // ignore storage failures
    }
  }, [known, on]);
  return !known && last;
}
