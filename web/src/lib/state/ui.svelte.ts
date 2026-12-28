// Passing messages (toasts, bottom right, gone after 3 s) and the one
// in-app question at a time (a themed dialog, never `window.confirm`).
const TOAST_MS = 3000;

/** A question with two answers, asked in the app's own dialog. Resolves with
 *  the answer, or null if it was dismissed. */
export type Choose = (q: { title: string; ok: string; alt?: string; danger?: boolean }) => Promise<"ok" | "alt" | null>;
/** A passing message (a toast), with optional extra words for its tooltip
 *  and a link it opens when clicked. */
export type Notify = (text: string, tip?: string, href?: string) => void;
/** A toast for something that went wrong, with optional extra words for its tooltip. */
export type Fail = (text: string, tip?: string) => void;

type Toast = { id: number; text: string; tip?: string; href?: string; error?: boolean };
type Question = Parameters<Choose>[0] & { answer: (a: "ok" | "alt" | null) => void };

export class Ui {
  toasts = $state<Toast[]>([]);
  // Raw: `answer` compares it with the question it made.
  question = $state.raw<Question | null>(null);
  #next = 1;

  notify: Notify = (text, tip, href) => this.#toast({ text, tip, href });

  fail: Fail = (text, tip) => this.#toast({ text, tip, error: true });

  #toast(t: Omit<Toast, "id">) {
    const toast = { id: this.#next++, ...t };
    // A newer message replaces an older one with the same words.
    this.toasts = [...this.toasts.filter((old) => old.text !== toast.text), toast].slice(-3);
    setTimeout(() => this.dismiss(toast.id), TOAST_MS);
  }

  dismiss(id: number) {
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  choose: Choose = (q) =>
    new Promise((resolve) => {
      this.question?.answer(null);
      const question: Question = {
        ...q,
        answer: (a) => {
          if (this.question === question) this.question = null;
          resolve(a);
        },
      };
      this.question = question;
    });
}
