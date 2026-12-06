export function everyLabel(minutes: number): string {
  return minutes === 0 ? "Off" : `Every ${minutes} minutes`;
}
