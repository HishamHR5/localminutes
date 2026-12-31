import { levelPercent } from './sound-meters';

describe('sound meter', () => {
  it('shows the level from -50 dB (empty) to 0 dB (full)', () => {
    expect(levelPercent(0)).toBe(0);
    expect(levelPercent(0.001)).toBe(0);
    expect(levelPercent(0.1)).toBe(60);
    expect(levelPercent(1)).toBe(100);
    expect(levelPercent(1.4)).toBe(100);
  });
});
