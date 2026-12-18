import { expect, test } from 'vitest';
import { buildEngineSetup, hasMatchingEngine } from './engineSetup';

test('external engine setup preserves Windows argument boundaries exactly', () => {
  const args = ['--config', 'C:\\Team Files\\agent.json', 'a "quoted" string', '', ' x ', '\\'];
  expect(buildEngineSetup(' Agent ', ' C:\\Program Files\\agent.exe ', args.map((value) => ({ value })))).toEqual({
    name: 'Agent', command: 'C:\\Program Files\\agent.exe', args,
  });
});

test('omitting all rows is different from supplying one empty argument', () => {
  expect(buildEngineSetup('A', 'agent.exe', [])?.args).toEqual([]);
  expect(buildEngineSetup('A', 'agent.exe', [{value: ''}])?.args).toEqual(['']);
  expect(buildEngineSetup('A', 'agent.exe', [{value: 'invalid\0'}])).toBeNull();
  expect(buildEngineSetup(' ', 'agent.exe', [])).toBeNull();
});

test('an uncertain registration only matches an existing identical argv vector in order', () => {
  const setup = buildEngineSetup('A', 'C:\\agent.exe', [{value:'one two'}, {value:''}])!;
  expect(hasMatchingEngine([{...setup, args: ['one', 'two', '']}], setup)).toBe(false);
  expect(hasMatchingEngine([{...setup, args: ['', 'one two']}], setup)).toBe(false);
  expect(hasMatchingEngine([{...setup, args: ['one two']}], setup)).toBe(false);
  expect(hasMatchingEngine([{...setup, command: null}, setup], setup)).toBe(true);
});
