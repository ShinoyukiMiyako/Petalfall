/** 星期下标：周一为 0，与日历列序一致。 */
export function mondayIndex(date: Date): number {
  return (date.getDay() + 6) % 7;
}
