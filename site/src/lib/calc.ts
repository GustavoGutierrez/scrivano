export interface EstimateInput {
  meetingsPerWeek: number;
  minutesPerMeeting: number;
  weeksPerYear: number;
}

export interface Estimate {
  minutesPerWeek: number;
  hoursPerWeek: number;
  hoursPerYear: number;
}

export const LIMITS = {
  meetingsPerWeek: { min: 0, max: 60 },
  minutesPerMeeting: { min: 0, max: 240 },
  weeksPerYear: { min: 0, max: 52 },
} as const;

function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(max, Math.max(min, value));
}

/**
 * The visitor's own estimate of the time they spend on notes today:
 * meetings × minutes per week, and × weeks per year. No other factor is applied.
 */
export function estimate(input: EstimateInput): Estimate {
  const meetings = clamp(input.meetingsPerWeek, LIMITS.meetingsPerWeek.min, LIMITS.meetingsPerWeek.max);
  const minutes = clamp(input.minutesPerMeeting, LIMITS.minutesPerMeeting.min, LIMITS.minutesPerMeeting.max);
  const weeks = clamp(input.weeksPerYear, LIMITS.weeksPerYear.min, LIMITS.weeksPerYear.max);
  const minutesPerWeek = meetings * minutes;
  return {
    minutesPerWeek,
    hoursPerWeek: minutesPerWeek / 60,
    hoursPerYear: (minutesPerWeek * weeks) / 60,
  };
}
