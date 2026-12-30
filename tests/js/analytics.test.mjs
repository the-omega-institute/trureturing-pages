import assert from 'node:assert/strict';
import test from 'node:test';
import { recordPage } from '../../site/assets/analytics.mjs';
import { analytics } from '../../site/assets/analytics-config.mjs';

const origin = 'https://www.trureturing.org';
const id = 'G-D3HVTJZBLZ';
const enabledConfig = { ...analytics, enabled: true };

function browser(url = '/atlas?q=private#private') {
  const scripts = [];
  const win = {
    navigator: {},
    location: new URL(url, origin),
    document: {
      title: 'private',
      referrer: 'https://search.example/private?q=private',
      createElement: () => ({}),
      head: { append: script => scripts.push(script) },
    },
  };
  return { win, scripts };
}

test('the deployed configuration leaves public visits free of Google requests until reporting is verified', () => {
  const { win, scripts } = browser();
  recordPage(win);
  assert.equal(scripts.length, 0);
  assert.equal(win.dataLayer, undefined);
});

test('queues a single sanitized view after denying storage, even on repeated initialization', () => {
  const { win, scripts } = browser();
  recordPage(win, enabledConfig);
  recordPage(win, enabledConfig);
  assert.equal(scripts.length, 1);
  assert.equal(scripts[0].src, 'https://www.googletagmanager.com/gtag/js?id=' + id);
  assert.equal(scripts[0].referrerPolicy, 'no-referrer');
  assert.equal(scripts[0].crossOrigin, 'anonymous');
  const commands = win.dataLayer.map(command => Array.from(command));
  assert.deepEqual(commands[0], ['consent', 'default', {
    analytics_storage: 'denied', ad_storage: 'denied',
    ad_user_data: 'denied', ad_personalization: 'denied',
  }]);
  assert.equal(commands[1][0], 'set');
  assert.equal(commands[1][1].send_page_view, false);
  assert.equal(commands[1][1].allow_ad_personalization_signals, false);
  assert.equal(commands[1][1].page_location, origin + '/atlas');
  assert.equal(commands[1][1].page_referrer, 'https://search.example/');
  assert.doesNotMatch(JSON.stringify(commands), /private/);
  const config = commands.find(([type]) => type === 'config');
  assert.equal(config[1], id);
  assert.equal(config[2].send_page_view, false);
  assert.equal(config[2].allow_google_signals, false);
  assert.equal(commands.filter(([type, event]) => type === 'event' && event === 'page_view').length, 1);
});

test('skips non-production, unlisted paths, browser opt-outs and disabled configuration', () => {
  for (const url of ['https://preview.example/atlas', 'http://' + new URL(origin).host + '/atlas',
    '/auth/callback', '/not-public', '/', '/404.html', '/trureturing-upload/privacy.html', '/review', '/spaces']) {
    const { win, scripts } = browser(url);
    recordPage(win, enabledConfig);
    assert.equal(scripts.length, 0, url);
    assert.equal(win.dataLayer, undefined);
  }
  for (const prefs of [{ doNotTrack: '1' }, { globalPrivacyControl: true }]) {
    const { win, scripts } = browser();
    win.navigator = prefs;
    recordPage(win, enabledConfig);
    assert.equal(scripts.length, 0);
  }
  const { win, scripts } = browser();
  recordPage(win, { enabled: false });
  assert.equal(scripts.length, 0);
});

test('a blocked script is nonfatal and reports no user data', t => {
  const { win, scripts } = browser();
  const log = t.mock.method(console, 'warn', () => {});
  recordPage(win, enabledConfig);
  scripts[0].onerror();
  assert.equal(log.mock.calls.length, 1);
  assert.doesNotMatch(JSON.stringify(log.mock.calls[0].arguments), /private/);
});

test('maps generated reader paths to stable labels without identifiers', () => {
  for (const [url, label] of [
    ['/atlas.html?lang=en', '/atlas'], ['/research', '/research'],
    ['/knowledge/node/private/', '/knowledge/node'], ['/results/private/index.html', '/results'],
    ['/visualize/viz/private/', '/visualize/viz'], ['/research/private/', '/research/problem'],
  ]) {
    const { win } = browser(url);
    recordPage(win, enabledConfig);
    assert.equal(win.dataLayer[1][1].page_location, origin + label);
    assert.doesNotMatch(JSON.stringify(win.dataLayer), /private/);
  }
});
