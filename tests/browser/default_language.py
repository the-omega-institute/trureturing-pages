"""Exercise canonical language URLs with the actual static clients and browser."""
from functools import partial
from http.server import ThreadingHTTPServer
from pathlib import Path
import shutil
import sys
import tempfile
import threading
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from lib.preview_server import PagesHTTPRequestHandler
from lib.visualize import mount_visualize


class QuietHandler(PagesHTTPRequestHandler):
    def log_message(self, *_):
        pass


def check(base, browser, storage_blocked=False):
    context = browser.new_context(locale='zh-CN')
    if storage_blocked:
        context.add_init_script("Object.defineProperty(window, 'localStorage', {get(){throw new Error('blocked')}})")
    else:
        context.add_init_script("localStorage.setItem('trureturing.language.v1','zh-CN'); localStorage.setItem('trv-lang','zh')")
    page = context.new_page()
    errors = []
    page.on('pageerror', lambda e: errors.append(str(e)))
    page.goto(base + 'millennium.html?problem=rh&node=A045&family=F08#details')
    page.locator('.site-language select').wait_for()
    assert page.locator('html').get_attribute('lang') == 'en'
    assert urlsplit(page.url).path.endswith('/millennium')
    page.locator('.site-language select').select_option('zh-CN')
    page.wait_for_url(lambda u: parse_qs(urlsplit(u).query).get('lang') == ['zh-CN'])
    page.wait_for_function("document.documentElement.lang === 'zh-CN'")
    page.locator('.site-language select').select_option('en')
    page.wait_for_url(lambda u: 'lang' not in parse_qs(urlsplit(u).query))
    page.wait_for_function("document.documentElement.lang === 'en'")
    assert parse_qs(urlsplit(page.url).query) == {'problem':['rh'], 'node':['A045'], 'family':['F08']}
    assert urlsplit(page.url).fragment == 'details'
    assert page.locator('header nav a[href*="lang=en"]').count() == 0
    page.goto(base + 'millennium.html?problem=rh&lang=en#details')
    page.locator('.site-language select').wait_for()
    assert 'lang' not in parse_qs(urlsplit(page.url).query)
    assert page.locator('html').get_attribute('lang') == 'en'
    page.goto(base + 'visualize/?lang=en#catalogue')
    page.locator('.card').first.wait_for()
    assert page.evaluate('TRV.lang()') == 'en'
    assert 'lang' not in parse_qs(urlsplit(page.url).query)
    assert urlsplit(page.url).fragment == 'catalogue'
    assert 'lang' not in parse_qs(urlsplit(page.locator('.pages-atlas-link').get_attribute('href')).query)
    page.get_by_role('button', name='中', exact=True).click()
    assert parse_qs(urlsplit(page.url).query).get('lang') == ['zh-CN']
    page.locator('.card h3 a').first.click()
    page.wait_for_function("window.TRV && TRV.lang() === 'zh'")
    assert parse_qs(urlsplit(page.url).query).get('lang') == ['zh-CN']
    page.get_by_role('button', name='EN', exact=True).click()
    assert 'lang' not in parse_qs(urlsplit(page.url).query)
    assert errors == [], errors
    context.close()


def main():
    with tempfile.TemporaryDirectory(prefix='pages-language-') as temp:
        root = Path(temp)
        for prefix in ['', 'project']:
            target = root / prefix
            shutil.copytree(ROOT / 'site', target, dirs_exist_ok=True)
            mount_visualize(target)
        server = ThreadingHTTPServer(('127.0.0.1', 0), partial(QuietHandler, directory=str(root)))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with sync_playwright() as playwright:
                browser = playwright.chromium.launch(headless=True)
                for prefix in ['', 'project/']:
                    for blocked in [False, True]:
                        check(f'http://127.0.0.1:{server.server_port}/{prefix}', browser, blocked)
                browser.close()
        finally:
            server.shutdown()
            server.server_close()
    print('PASS: default English, legacy cleanup, Chinese switching, query/hash state, Visualize, blocked storage and project prefixes')


if __name__ == '__main__':
    main()
