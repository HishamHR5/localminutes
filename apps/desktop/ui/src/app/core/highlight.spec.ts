import { highlight } from './highlight';

const show = (text: string, query: string) =>
  highlight(text, query)
    .map((p) => (p.hit ? `[${p.text}]` : p.text))
    .join('');

describe('highlight', () => {
  it('marks full words in each form of the letters', () => {
    expect(show('The Login bug, and the login.', 'login BUG')).toBe('The [Login] [bug], and the [login].');
    expect(show('Two logins', 'login')).toBe('Two logins');
    expect(show('The café opens', 'Cafe')).toBe('The [café] opens');
  });

  it('keeps the full text', () => {
    const text = 'log-in: (one) <b>two</b> ';
    expect(highlight(text, 'log-in two').map((p) => p.text).join('')).toBe(text);
    expect(highlight(text, '').map((p) => p.text)).toEqual([text]);
    expect(highlight('', 'x')).toEqual([]);
  });
});
