export class ReadingWindow {
  private streak = 0;
  constructor(public current: number) {}

  move(page: number) {
    const delta = page - this.current;
    if (!delta) return;
    this.streak = Math.abs(delta) === 1 ? (Math.sign(this.streak) === delta ? this.streak + delta : delta) : 0;
    this.current = page;
  }

  nearby() {
    const step = Math.sign(this.streak) || 1;
    const n = this.current;
    return Math.abs(this.streak) >= 2 ? [n + step, n + 2 * step, n - step, n + 3 * step] : [n + step, n - step];
  }

  contains(n: number) {
    return n === this.current || this.nearby().includes(n);
  }
}
