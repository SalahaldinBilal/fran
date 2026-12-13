import { fuzzyMatch } from "@core/helpers/fuzzy";
import { CommitSummary } from "@core/types";

// As good as a whole word at the start, like Rust's `ID_SCORE`.
const ID_SCORE = 3000;

// The same rule and score as Rust's `matching_commits`: each word is found in the subject, or the name or email of the
// author or a co-author, or starts the commit id, and scores by the field it matches best in. Null when a word isn't
// found.
export function commitScore(query: string, commit: CommitSummary): number | null {
  const words = query.trim().split(/\s+/).filter(Boolean);
  const fields = [commit.subject, commit.author, commit.email, ...commit.coAuthors.flatMap(person => [person.name, person.email])];
  let total = 0;
  for (const word of words) {
    const scores = fields.map(field => fuzzyMatch(word, field)?.score ?? null);
    if (commit.id.startsWith(word.toLowerCase())) scores.push(ID_SCORE);
    const found = scores.filter((score): score is number => score !== null);
    if (found.length === 0) return null;
    total += Math.max(...found);
  }
  return total / Math.max(words.length, 1);
}

// Used on the loaded commits while Rust reads the whole branch.
export function searchLoaded<C extends CommitSummary>(query: string, commits: readonly C[], bestFirst: boolean): C[] {
  const scored = commits.flatMap((commit, order) => {
    const score = commitScore(query, commit);
    return score === null ? [] : [{ commit, score, order }];
  });
  if (bestFirst) scored.sort((a, b) => b.score - a.score || a.order - b.order);
  return scored.map(entry => entry.commit);
}

// The words of the query found in this text, for marking only what matched there.
export function wordsIn(query: string, text: string): string {
  return query.trim().split(/\s+/).filter(word => word && fuzzyMatch(word, text) !== null).join(" ");
}
