import { closeWindow } from "../lib/ipc";
import { describe, type WinQuestion, type WinSession } from "../lib/winsession";
import { Button, Modal } from "./ui";

/** The host has several Windows sessions and shows nothing until one is chosen. Cancel (Escape) ends the connection. */
export function WindowsSessions({ q, onChoose }: { q: WinQuestion; onChoose: (s: WinSession) => void }) {
  return (
    <Modal width={400} onClose={closeWindow} outside={false}>
      <h2 className="text-headline font-semibold">Choose a Windows session</h2>
      {q.note && (
        <p role="alert" className="mt-2 text-callout">
          {q.note}
        </p>
      )}
      {!q.shown && <p className="mt-2 text-callout text-muted">The remote computer has more than one. Switching to another one takes a few seconds.</p>}
      <div className="mt-4 flex flex-col gap-2">
        {q.sessions.map((s) => {
          const { type, user } = describe(s);
          const current = s.sid === q.current;
          return (
            <Button key={s.sid} data-autofocus={current || undefined} aria-current={current || undefined} className="w-full !justify-start" onClick={() => onChoose(s)}>
              <span>{type}</span>
              <span className="min-w-0 truncate text-muted">{user || "Nobody signed in"}</span>
              {current && <span className="ml-auto text-footnote text-muted">Current</span>}
            </Button>
          );
        })}
      </div>
      <Button variant="ghost" className="mt-6 w-full" onClick={closeWindow}>
        Cancel
      </Button>
    </Modal>
  );
}
