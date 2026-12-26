export const total = (xs: number[]): number => xs.reduce((a, b) => a + b, 0);
export const pick = (a: number | null, b: number) => a ?? b;
