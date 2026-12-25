import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { delimiter, join } from 'node:path';

export function chromePath() {
  if (process.env.CHROME_PATH) return process.env.CHROME_PATH;
  const apps = ['/Applications', join(homedir(), 'Applications')];
  const dirs = (process.env.PATH || '').split(delimiter).filter(Boolean);
  return [
    ...apps.flatMap(dir => ['Google Chrome', 'Chromium'].map(app => join(dir, app + '.app/Contents/MacOS', app))),
    ...dirs.flatMap(dir => ['google-chrome', 'chromium', 'chromium-browser'].map(bin => join(dir, bin))),
  ].find(existsSync);
}
