import { defaults, scores, type Study } from "../web/src/lib/benchmark";

const { trials }: Study = await Bun.file(process.argv[2]).json();
const plans: [string, string, number, number[]][] = await Bun.stdin.json();
const lookup = new Map(trials.map(t => [t.engine + t.trial, t.pages]));
console.log(JSON.stringify(plans.map(([first, second, pass, pages]) => {
  const replace = new Set(pages);
  const other = new Map(lookup.get(second + pass)!.map(p => [p.page, p]));
  const selected = lookup.get(first + pass)!.map(p => replace.has(p.page) ? other.get(p.page)! : p);
  return scores(selected, defaults).score;
})));
