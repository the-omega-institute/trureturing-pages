"""Native browser acceptance: preserve the original visualization and academic theme."""
import argparse
from functools import partial
from http.server import ThreadingHTTPServer
import json
import gzip
import re
from pathlib import Path
import threading
import sys
from urllib.parse import urljoin, urlsplit
from playwright.sync_api import sync_playwright, expect
sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from lib.preview_server import PagesHTTPRequestHandler

def assert_readable_text(page):
    def luminance(rgb):
        values=[int(n)/255 for n in re.findall(r"\d+",rgb)[:3]]
        values=[v/12.92 if v<=0.04045 else ((v+0.055)/1.055)**2.4 for v in values]
        return sum(v*w for v,w in zip(values,[.2126,.7152,.0722]))
    background=luminance(page.evaluate('getComputedStyle(document.body).backgroundColor'))
    for selector,minimum in [('.rw-next-step',16),('.rw-next-label',14),('.rw-direction-title',20),('.rw-frontier-meta',14),('.rw-frontier-targets a',15)]:
        for item in page.locator(selector).all():
            style=item.evaluate('e=>({color:getComputedStyle(e).color,size:parseFloat(getComputedStyle(e).fontSize)})')
            ink=luminance(style['color'])
            assert style['size']>=minimum,(selector,style)
            assert (max(ink,background)+.05)/(min(ink,background)+.05)>=4.5,(selector,style)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--site',type=Path,required=True);parser.add_argument('--output',type=Path,required=True)
    args=parser.parse_args();args.output.mkdir(parents=True,exist_ok=True)
    server=ThreadingHTTPServer(('127.0.0.1',0),partial(PagesHTTPRequestHandler,directory=str(args.site.resolve())))
    threading.Thread(target=server.serve_forever,daemon=True).start()
    base=f'http://127.0.0.1:{server.server_port}/';events=[];errors=[];requests=[]
    with sync_playwright() as p:
        browser=p.chromium.launch(headless=True)
        page=browser.new_page(viewport={'width':1440,'height':1000},reduced_motion='reduce')
        page.on('pageerror',lambda e:errors.append(str(e)));page.on('request',lambda r:requests.append(r.url))
        page.add_init_script("window.__shifts=[];new PerformanceObserver(l=>{for(const e of l.getEntries())if(!e.hadRecentInput)window.__shifts.push(e.value)}).observe({type:'layout-shift',buffered:true});")
        page.goto(base+'research.html?lang=en',wait_until='networkidle')
        assert page.evaluate('getComputedStyle(document.body).backgroundColor')=='rgb(247, 248, 250)'
        assert 'Georgia' in page.locator('.news-heading h1').evaluate('e=>getComputedStyle(e).fontFamily')
        assert page.locator('[data-result-row]').count()==0
        assert page.locator('.research-highlights').count()==1
        milestones=json.loads((args.site/'assets/research-milestones.json').read_text())
        featured=milestones['policy']['featured_count']
        assert page.locator('.highlight-card').count()==min(featured,len(milestones['results']))
        assert page.locator('template[data-research-highlight]').count()==max(0,len(milestones['results'])-featured)
        assert all(item['score']>=milestones['policy']['minimum_score'] for item in milestones['results'])
        assert page.locator('.featured-discoveries [data-milestone-id]').evaluate_all('cards => cards.map(card => card.dataset.milestoneId)')==[item['id'] for item in milestones['results'][:milestones['policy']['featured_count']]]
        assert page.locator('.question-authors,.selection-note,.research-news-intro').count()==0
        if page.locator('.highlight-card').count():
            stories=page.locator('.featured-discoveries .discovery-story').evaluate_all('nodes=>nodes.map(n=>n.getBoundingClientRect().toJSON())')
            assert all(story['width']>=500 for story in stories),stories
            cards=page.locator('.featured-discoveries .highlight-card').evaluate_all('nodes=>nodes.map(n=>n.getBoundingClientRect().toJSON())')
            assert all(cards[i]['bottom']<=cards[i+1]['top'] for i in range(len(cards)-1)),cards
        assert 'Fin 16' not in page.locator('#highlights').inner_text()
        assert 'The released statement is proved.' not in page.locator('#highlights').inner_text()
        assert page.locator('#highlights + #publications').count()==1
        assert page.locator('#activities').count()==0
        catalog=json.loads((args.site/'assets/research-news.json').read_text())
        for paper in catalog['publications']:
            card=page.locator('[id="'+paper['id']+'"]')
            assert card.locator('h3').inner_text()==paper['title']
            assert card.locator('h3 a').get_attribute('href')==paper['url']
        published=json.loads((args.site/'assets/publication-index.json').read_text())
        for paper in published['publications']:
            if 'arxiv.org/abs/' in paper['url']:
                card=page.locator('[id="'+paper['id']+'"]')
                assert card.locator('.journal-mark').count()==0,paper['title']
                img=card.locator('.paper-preview img')
                img.scroll_into_view_if_needed()
                img.evaluate('e=>e.decode()')
                assert img.evaluate('e=>e.naturalWidth>0'),paper['title']
        page.locator('#publications').scroll_into_view_if_needed()
        page.screenshot(path=str(args.output/'research-publications-desktop.png'),full_page=True)
        events.append('Research presents papers and preprints without the duplicate result archive')
        page.goto(base+'conjectures.html?lang=en',wait_until='networkidle')
        rows=page.locator('#results [data-result-row]')
        result_catalog=page.locator('#result-catalog').evaluate('e=>JSON.parse(e.textContent)')
        total=len(result_catalog)
        assert total>0
        assert rows.evaluate_all("rows => rows.every(row => row.firstElementChild.tagName === 'SUMMARY')")
        assert page.locator('#results [data-result-row]:visible').count()==min(8,total)
        assert page.locator('nav[aria-label="Primary navigation"] a[href*="spaces.html"]:visible').count()==0
        assert page.locator('[data-rank-dimension],[data-result-collection],[data-curated-source]').count()==0
        assert page.locator('#conjecture-overview').count()==1
        assert page.locator('#conjecture-overview .overview-map').count()==1
        assert not page.locator('#conjecture-overview-title').is_visible()
        assert page.locator('.release-summary').is_visible()
        assert page.locator('#resolved-results-title').is_visible()
        assert page.locator('.result-impact-tag').count()==min(8,total)
        rail = rows.first.locator('.result-impact-list').bounding_box()
        description = rows.first.locator('.result-summary').bounding_box()
        assert rail['x'] + rail['width'] < description['x']
        assert rows.first.bounding_box()['y'] < 550
        for field in ['question', 'finding', 'impact']:
            assert rows.first.locator(f'[data-story-field="{field}"]').is_visible(),field
        ranked=json.loads((args.site/'assets/contribution-index.json').read_text())['results']
        assert len(ranked)==total and all(isinstance(r['score'],(int,float)) for r in ranked)
        assert [r['score'] for r in ranked]==sorted((r['score'] for r in ranked),reverse=True)
        assert [item['id'] for item in milestones['results']]==[item['id'] for item in ranked if item['research_news']['eligible']]
        assert [r['id'] for r in result_catalog]==['resolved-'+r['id'] for r in ranked]
        assert rows.evaluate_all('rows => rows.map(row => row.id)')==['resolved-'+r['id'] for r in ranked[:8]]
        translation_cache=json.loads((args.site/'assets/locales/research.zh-CN.v1.json').read_text())
        accepted=translation_cache['entries']
        if accepted:
            page.goto(base+'conjectures.html?lang=zh-CN',wait_until='networkidle')
            page.wait_for_selector('.story-copy[data-translated="true"]')
            assert page.locator('.story-copy[lang="zh-CN"]:visible').count()>0
            for node in page.locator('.story-copy:visible').all():
                key=node.get_attribute('data-translation-source')
                assert node.get_attribute('lang')==('zh-CN' if key in accepted else 'en')
            assert page.locator('a[href*="version-status"]').count()==0
            translated_row=page.locator('[data-result-row]:has([data-translated="true"])').first
            key=translated_row.locator('[data-translation-source]').first.get_attribute('data-translation-source')
            headline=accepted[key]['fields']['headline']
            page.locator('#results-query').fill(headline)
            assert translated_row.is_visible()
            translated_row.locator(':scope > summary').click()
            page.wait_for_function("key => [...document.querySelectorAll('[data-translation-source]')].filter(n=>n.dataset.translationSource===key && n.checkVisibility()).every(n=>n.dataset.translated==='true')",arg=key)
            for field in ['question','finding','impact']:
                assert translated_row.locator(f'[data-translation-field="{field}"]').first.get_attribute('lang')=='zh-CN'
            page.screenshot(path=str(args.output/'conjecture-chinese-reviewed.png'),full_page=True)
            bad=json.loads(json.dumps(translation_cache))
            for entry in bad['entries'].values():entry['review']['passed']=False
            cache_route='**/assets/locales/research.zh-CN.v1.json'
            page.route(cache_route,lambda route:route.fulfill(json=bad))
            page.reload(wait_until='networkidle')
            assert page.locator('[data-translated]').count()==0
            assert page.locator('.story-copy[lang="en"]:visible').count()>0
            page.unroute(cache_route)
            page.goto(base+'conjectures.html?lang=en',wait_until='networkidle')
            assert page.locator('.story-copy[lang="zh-CN"]:visible').count()==0
            assert page.locator('.story-copy[lang="en"]:visible').count()>0
            events.append('Reviewed Chinese content, Chinese search and expanded fields work; unreviewed cache falls back to original text')
            delayed=browser.new_context()
            delayed_page=delayed.new_page()
            held=[]
            delayed_page.add_init_script("addEventListener('research-translations-ready',()=>window.__translationsReady=true)")
            delayed_page.route('**/assets/research-index.mjs*',lambda route:held.append(route))
            delayed_page.goto(base+'conjectures.html?lang=zh-CN',wait_until='commit')
            delayed_page.wait_for_function('window.__translationsReady===true')
            assert held
            for route in held:route.continue_()
            delayed_page.wait_for_selector('[data-index-controls]:visible')
            delayed_page.wait_for_function("headline => document.querySelector('[data-research-index]').resultRecords.some(record=>record.search.includes(headline.toLowerCase()))",arg=headline)
            delayed_page.locator('#results-query').fill(headline)
            expect(delayed_page.locator('[data-result-row]')).not_to_have_count(0)
            delayed.close()
            events.append('Chinese search works when translations finish before the search module loads')
        page.screenshot(path=str(args.output/'conjecture-contributions-desktop.png'),full_page=True)
        events.append('The first viewport shows contributions already ranked from existing upstream content; no dimension or source choices')
        if total>8:
            page.locator('[data-result-more]').click()
            expect(page.locator('[data-result-row]:visible')).to_have_count(min(16,total))
            assert page.locator('[data-result-row] > summary').nth(8).evaluate('e=>e===document.activeElement')
        page.locator('#results-query').fill('no-matching-result-0xdeadbeef')
        expect(page.locator('[data-result-empty]')).to_be_visible()
        expect(page.locator('[data-result-row]:visible')).to_have_count(0)
        page.locator('[data-clear-search]').click()
        expect(page.locator('[data-result-row]:visible')).to_have_count(min(8,total))
        title=rows.first.locator('summary strong').inner_text()
        page.locator('#results-query').fill(title)
        assert rows.first.is_visible()
        rows.first.locator(':scope > summary').click()
        assert not rows.first.locator('.news-result').is_visible()
        rows.first.locator('.verification-details > summary').click()
        assert rows.first.locator('.news-result').is_visible()
        assert rows.first.locator('.result-statement').is_visible()
        assert rows.first.locator('.result-statement').inner_text().strip()
        page.screenshot(path=str(args.output/'research-result-expanded.png'),full_page=True)
        identity=rows.last.locator('.news-result').get_attribute('id')
        page.goto(base+'research.html?lang=en#'+identity,wait_until='networkidle')
        assert page.locator('[id="'+identity+'"]').is_visible()
        page.goto(base+'research.html?lang=en#resolved-'+identity,wait_until='networkidle')
        page.locator('#resolved-'+identity+' .verification-details > summary').click()
        assert page.locator('[id="'+identity+'"] .result-statement').is_visible()
        page.goto(base+'research.html?lang=en#results-oeis',wait_until='networkidle')
        assert page.locator('#results').is_visible()
        assert page.locator('[data-result-row]:visible').count()==min(8,total)
        # Source intros such as "The OEIS entry states, verbatim:" must include
        # the following quote on the first expansion, not behind another toggle.
        records=json.loads((args.site/'assets/research-news.json').read_text())['results']
        quotations=[r for r in records if r.get('summary','').endswith(':') and '\n\n>' in r.get('scope','')]
        for record in quotations[:2]:
            page.goto(base+'research.html?lang=en#resolved-'+record['id'],wait_until='networkidle')
            page.locator('#resolved-'+record['id']+' .verification-details > summary').click()
            card=page.locator('[id="'+record['id']+'"]')
            assert card.locator('.result-statement blockquote').first.is_visible()
            assert not card.locator('details').evaluate('e=>e.open')
        events.append('Full source quotations remain intact inside Verification details; duplicate archive is absent')
        events.append('Search preserves ranking; reset, pagination, keyboard focus and old result/source permalinks work')
        plain=browser.new_context(java_script_enabled=False)
        plain_page=plain.new_page()
        plain_page.goto(base+'conjectures.html?lang=en')
        assert plain_page.locator('[data-result-row]:visible').count()==min(8,total)
        assert plain_page.locator('noscript a').count()==total
        plain_page.locator('[data-result-row] > summary').last.click()
        plain_page.locator('.verification-details > summary').last.click()
        assert plain_page.locator('.news-result').last.is_visible()
        plain.close()
        events.append('All source results and their evidence remain accessible without JavaScript')
        requests.clear();page.goto(base+'conjectures.html?lang=en',wait_until='networkidle')
        assert not any('research-catalog.json' in u or 'research-workbench.mjs' in u for u in requests)
        assert page.locator('.contribution-heading').count()==1
        assert page.locator('.research-browser,.research-stats,#research-workbench,#completed-dossiers').count()==0
        assert page.evaluate('getComputedStyle(document.body).backgroundColor')=='rgb(247, 248, 250)'
        assert page.evaluate('window.__shifts.reduce((a,b)=>a+b,0)')<0.1
        curated=page.locator('[data-curated-question]')
        assert curated.count()==19
        assert page.locator('[data-curated-question]:visible').count()==0
        page.locator('#more-questions > summary').click()
        assert page.locator('[data-curated-question]:visible').count()==6
        page.screenshot(path=str(args.output/'conjectures-library-desktop.png'),full_page=True)
        page.locator('#curated-search').fill('A006577')
        assert page.locator('[data-curated-question]:visible').count()==1
        assert 'Collatz' in page.locator('[data-curated-question]:visible').inner_text()
        page.locator('#curated-search').fill('no-question-matches')
        assert page.locator('#curated-empty').is_visible()
        page.locator('#curated-reset').click()
        page.locator('[data-curated-field="computation"]').click()
        assert page.locator('[data-curated-question]:visible').count()==1
        assert '22-state' in page.locator('[data-curated-question]:visible').inner_text()
        page.locator('#curated-reset').click()
        page.locator('#curated-more').click()
        assert page.locator('[data-curated-question]:visible').count()==12
        page.goto(base+'conjectures.html?lang=en#direction-sic-povm-all-dimensions',wait_until='networkidle')
        assert page.locator('#direction-sic-povm-all-dimensions').is_visible()
        assert page.locator('#direction-sic-povm-all-dimensions > details').evaluate('e=>e.open')
        page.goto(base+'conjectures.html?lang=en#rp=thue-morse-nonautomaticity',wait_until='networkidle')
        page.wait_for_function("document.querySelector('#question-thue-morse-nonautomaticity').open")
        assert page.locator('#question-thue-morse-nonautomaticity').is_visible()
        assert page.locator('#research-workbench').count()==0
        page.locator('#question-thue-morse-nonautomaticity').screenshot(path=str(args.output/'conjectures-subquestion.png'))
        events.append('Secondary open questions retain field/search, pagination, reset and legacy subquestion links without source grouping')
        assert page.locator('.horizon-card').count()==0
        assert page.locator('[data-question-group]').count()==3
        plain=browser.new_context(java_script_enabled=False)
        plain_page=plain.new_page();plain_page.goto(base+'conjectures.html?lang=en')
        plain_page.locator('#more-questions > summary').click()
        assert plain_page.locator('[data-curated-question]:visible').count()==19
        assert plain_page.locator('.curated-target').count()==34
        plain.close()
        events.append('All 19 curated questions and 34 subquestions remain available without JavaScript; unrelated future pursuits are removed')
        requests.clear()
        page.goto(base+'atlas.html?lang=en',wait_until='domcontentloaded')
        page.wait_for_function('window.atlasDiagnostics?.().visuals.batchedNodes>0',timeout=60000)
        overview=page.evaluate('window.atlasDiagnostics()')
        assert overview['visuals']['batchedNodes']==overview['nodes']
        assert overview['visuals']['nodeDrawCalls']==1
        assert overview['visuals']['batchedImports']==overview['edges']
        assert page.locator('nav[aria-label="Primary navigation"] a[href*="knowledge/"],nav[aria-label="Primary navigation"] a[href*="evolution"]').count()==0
        assert not any('library-history.v1.json' in u or 'architecture-history.v1.json' in u for u in requests)
        page.locator('#evolution > summary').click()
        page.wait_for_selector('#evolution[data-loaded="true"]')
        growth_index=json.loads((args.site/'data/library-history.v1.json').read_text())['entries']
        assert page.locator('#evolution input').input_value()==str(len(growth_index)-1)
        page.locator('#evolution input').fill('0')
        assert f'{growth_index[0]["node_count"]:,}' in page.locator('#evolution').inner_text()
        assert not any('/data/library/' in u or '/data/architecture/' in u for u in requests)
        page.locator('#evolution').screenshot(path=str(args.output/'atlas-integrated-growth.png'))
        events.append('Explore batches every published module/import; Library and growth are secondary, with no archive snapshot downloads')
        # History streams all published snapshots. Wait for its verified scene
        # below instead of requiring every request to finish during navigation.
        # The current corpus has 250 observations; include digest verification
        # and scene construction in the full-history readiness deadline.
        page.goto(base+'evolution.html?lang=en',wait_until='domcontentloaded')
        page.wait_for_function('typeof window.architectureHistoryDiagnostics === "function"',timeout=180000)
        before=page.evaluate('window.architectureHistoryDiagnostics()')
        assert before['sceneNodes']>0 and before['sceneEdges']>0
        assert page.locator('#evolution-map canvas').count()==1
        assert page.locator('#evolution-reader-status').count()==0
        assert page.locator('#lineage-release').count()==1
        assert page.locator('#release-play').count()==1
        assert page.locator('.lineage-guide').count()==1
        page.wait_for_selector('#release-content-changes[data-state="ready"]',state='attached',timeout=60000)
        assert before['mode']=='time'
        assert 0 < before['growth']['lanes'] <= 8
        assert page.locator('.growth-domain[data-lane="Naming"]').count()==0
        page.locator('.growth-domain[data-lane="number-theory"]').click()
        assert page.locator('.growth-domain[data-lane="number-theory/Arith"]').count()==1
        page.locator('.growth-controls button').click()
        assert page.locator('.growth-domain').count()==before['growth']['lanes']
        assert page.locator('#evolution-growth').bounding_box()['y'] < 320
        assert page.locator('#evolution-growth .growth-birth').count()>0
        assert page.locator('#evolution-growth .growth-connection').count()>0
        assert page.locator('#release-story').bounding_box()['y'] > page.locator('#evolution-growth').bounding_box()['y']
        assert not page.locator('#release-story').evaluate('e=>e.open')
        page.locator('#release-story > summary').click()
        # Independently find a real adjacent pair with added source modules.
        library=json.loads((args.site/'data/library-history.v1.json').read_text())['entries']
        architecture=json.loads((args.site/'data/architecture-history.v1.json').read_text())['entries']
        archived={(e['truth_release_digest'],e['atlas_graph_digest']):e for e in library}
        def read_content(entry):
            data=(args.site/entry['path']).read_bytes()
            return json.loads(gzip.decompress(data) if entry['path'].endswith('.gz') else data)
        for target in range(len(architecture)-1,0,-1):
            pair=[archived.get((e['truth_release_digest'],e['atlas_graph_digest'])) for e in architecture[target-1:target+1]]
            if not all(pair):continue
            if not all((args.site / entry['path']).exists() for entry in pair):continue
            old,new=map(read_content,pair)
            old_ids={n['id'] for n in old['graph']['nodes'] if n['kind']=='truth'}
            new_ids={n['id'] for n in new['graph']['nodes'] if n['kind']=='truth'}
            if new_ids-old_ids:break
        else:raise AssertionError('Published history has no comparable module additions')
        page.locator('#lineage-release').evaluate("(e,i)=>{e.value=i;e.dispatchEvent(new Event('input',{bubbles:true}))}",target)
        page.wait_for_selector(f'#release-content-changes[data-state="ready"][data-observation="{target}"]',timeout=60000)
        assert int(page.locator('[data-change-count="added"] strong').inner_text())==len(new_ids-old_ids)
        page.locator('[data-change-kind="added"]').click()
        page.wait_for_function("[...document.querySelectorAll('[data-change-record]')].length>0")
        first_change=page.locator('[data-change-record]').first
        changed_id=first_change.get_attribute('data-change-record')
        assert changed_id in new_ids-old_ids
        href=first_change.locator('a').first.get_attribute('href')
        from urllib.parse import parse_qs, urlparse
        route = urlparse(href)
        assert route.path.endswith('/library-version')
        assert parse_qs(route.fragment) == {'release': [new['truth_release_digest']], 'node': [changed_id]}
        page.locator('[data-change-search]').fill('no-matching-change-0xdeadbeef')
        page.wait_for_function("document.querySelector('[data-change-record]')===null")
        assert 'No matches' in page.locator('[data-change-records]').inner_text()
        page.locator('[data-change-search]').fill('')
        page.wait_for_selector('[data-change-record]')
        page.locator('[data-change-record]').first.get_by_role('button',name='Locate on graph').click()
        assert page.evaluate('window.architectureHistoryDiagnostics().selected')==changed_id
        page.locator('#lineage-clear').click()
        # Rapid changes must settle on the last selected pair, even if earlier
        # snapshot requests complete later.
        page.locator('#lineage-release').evaluate("(e,i)=>{for(const n of [i,0,i-1,i]){e.value=n;e.dispatchEvent(new Event('input',{bubbles:true}))}}",target)
        page.wait_for_selector(f'#release-content-changes[data-state="ready"][data-observation="{target}"]',timeout=60000)
        assert int(page.locator('[data-change-count="added"] strong').inner_text())==len(new_ids-old_ids)
        page.screenshot(path=str(args.output/'evolution-release-changes.png'),full_page=True)
        page.locator('#lineage-release').evaluate("(e,i)=>{e.value=i;e.dispatchEvent(new Event('input',{bubbles:true}))}",before['observation'])
        page.wait_for_selector(f'#release-content-changes[data-state="ready"][data-observation="{before["observation"]}"]',timeout=60000)
        events.append('Exact adjacent release content yields readable counts, module explanations, pinned links, filters and synchronized graph selection')
        page.screenshot(path=str(args.output/'evolution-restored-desktop.png'),full_page=True)
        page.locator('#release-story > summary').click()
        page.locator('#evolution-detail .architecture-rank').first.click()
        page.wait_for_function("document.querySelector('.group-explanation') && !document.querySelector('.group-explanation').textContent.startsWith('Loading')")
        assert page.locator('.group-connections').count()==2
        assert page.locator('#lineage-group .group-module').count()>0
        page.screenshot(path=str(args.output/'evolution-selected-desktop.png'),full_page=True)
        events.append('Selection shows sourced examples, a release-bound explanation and prerequisite/consumer groups')
        selected_before=page.evaluate('window.architectureHistoryDiagnostics().selected')
        page.locator('[data-lineage="time"]').click()
        assert page.evaluate('window.architectureHistoryDiagnostics().mode')=='time'
        assert '→' in page.locator('#release-comparison').inner_text()
        page.locator('#previous-observation').click()
        assert page.evaluate('window.architectureHistoryDiagnostics().observation')==before['observation']-1
        assert page.evaluate('window.architectureHistoryDiagnostics().selected')==selected_before
        page.wait_for_function('Number(document.querySelector(".architecture-scrubber").value) === window.architectureHistoryDiagnostics().observation')
        assert page.locator('.architecture-observation strong').inner_text().startswith('Observation '+str(before['observation']))
        page.locator('.architecture-scrubber').press('ArrowLeft')
        page.wait_for_function('Number(document.querySelector(".architecture-scrubber").value) === Number(document.querySelector("#lineage-release").value)')
        page.screenshot(path=str(args.output/'evolution-time-comparison.png'),full_page=True)
        page.locator('[data-lineage="dependency"]').click()
        page.locator('#show-changes').uncheck()
        page.locator('#show-changes').check()
        page.locator('[data-lineage="dependency"]').click()
        page.locator('#lineage-release').evaluate("e=>{e.value=0;e.dispatchEvent(new Event('input',{bubbles:true}))}")
        assert page.evaluate('window.architectureHistoryDiagnostics().observation')==0
        assert 'baseline' in page.locator('#release-change-summary').inner_text().lower()
        page.wait_for_function("document.querySelector('#release-content-changes').dataset.state!=='loading'")
        assert page.locator('button[data-change-count]:visible').count()==0
        assert page.locator('#release-content-changes').get_attribute('data-state') in ('ready','unavailable')
        page.locator('#release-play').click()
        page.wait_for_function('window.architectureHistoryDiagnostics().observation > 1')
        page.locator('#release-play').click()
        assert page.locator('#release-play').get_attribute('aria-label')=='Play release evolution'
        events.append('Playback advances the original graph and pauses normally')
        events.append('The original graph, time view, controls and baseline semantics work with real history')
        assert page.locator('#publication-status,a[href*="version-status"]').count()==0
        # A corrupt Library artifact must never turn into zero changes, and a
        # retry must evict the failed request instead of caching failure forever.
        latest_path=library[-1]['path']
        isolated=browser.new_context()
        unavailable=isolated.new_page()
        unavailable.on('pageerror',lambda e:errors.append(str(e)))
        unavailable.route('**/'+latest_path,lambda route:route.fulfill(status=200,body='corrupt snapshot'))
        unavailable.goto(base+'evolution.html?lang=en',wait_until='domcontentloaded')
        unavailable.wait_for_function('typeof window.architectureHistoryDiagnostics === "function"',timeout=180000)
        unavailable.wait_for_selector('#release-content-changes[data-state="unavailable"]',state='attached',timeout=60000)
        unavailable.locator('#release-story > summary').click()
        assert unavailable.locator('button[data-change-count]:visible').count()==0
        assert unavailable.locator('#evolution-map canvas').count()==1
        unavailable.unroute('**/'+latest_path)
        unavailable.get_by_role('button',name='Retry comparison').click()
        unavailable.wait_for_selector('#release-content-changes[data-state="ready"]',timeout=60000)
        isolated.close()
        events.append('Corrupt content fails visibly without blocking the graph; retry recovers after the artifact is available')
        page.goto(base+'spaces.html?lang=en',wait_until='domcontentloaded')
        page.wait_for_function("window.atlasDiagnostics?.().mode === 'dependency'",timeout=60000)
        assert page.url == base
        assert page.locator('[data-mode]').evaluate_all("buttons => buttons.map(button => button.dataset.mode)")==['theory','structure','dependency']
        assert page.locator('#spaces-compare').count()==0
        events.append('Legacy Spaces opens Dependency with three ordered Atlas views and a clean home URL')
        dependency = page.evaluate("window.atlasDiagnostics({includeGraph:true})")
        assert dependency['layout']=='atlas-stable-family-depth'
        assert len({p['color'] for p in dependency['positions'].values()})>=8
        assert all(dependency['positions'][a]['y']>dependency['positions'][b]['y'] for a,b in dependency['edgePairs'])
        page.locator('[data-mode="structure"]').click()
        connection = page.evaluate("window.atlasDiagnostics({includeGraph:true})")
        assert dependency['edgePairs']==connection['edgePairs']
        assert all(p['x']==connection['positions'][key]['x'] and p['color']==connection['positions'][key]['color'] for key,p in dependency['positions'].items())
        events.append('Stable Dependency retains family positions and colors while arranging every import by depth')
        for name in ['research','conjectures','evolution']:
            page.set_viewport_size({'width':390,'height':844})
            page.goto(base+name+'.html?lang=en',
                      wait_until='domcontentloaded' if name=='evolution' else 'networkidle')
            if name=='evolution':
                page.wait_for_function('typeof window.architectureHistoryDiagnostics === "function"',timeout=180000)
            assert page.evaluate('document.documentElement.scrollWidth <= innerWidth+1'),name
            page.screenshot(path=str(args.output/(name+'-restored-mobile.png')),full_page=True)
            if name=='conjectures':
                assert page.locator('.release-summary').bounding_box()['y'] < 540
                assert not page.locator('#conjecture-overview-title').is_visible()
                first_result = page.locator('[data-result-row]').first
                rail = first_result.locator('.result-impact-list').bounding_box()
                description = first_result.locator('.result-summary').bounding_box()
                assert description['y'] + description['height'] <= rail['y']
                page.locator('#more-questions > summary').click()
                assert page.locator('[data-curated-question]:visible').count()==6
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth+1')
                page.locator('.curated-collection').screenshot(path=str(args.output/'conjectures-directions-mobile.png'))
        events.append('Restored pages fit a 390px viewport')
        browser.close()
    server.shutdown()
    report={'scenarios':events,'page_errors':errors,'transport':'native-local-http','modules':'native-esm',
        'inputs':json.loads((args.site/'preview-inputs.json').read_text()),'deployed':False}
    (args.output/'browser-report.json').write_text(json.dumps(report,indent=2)+'\n')
    if errors:raise AssertionError(errors)
    print(json.dumps(report,indent=2))

if __name__=='__main__':main()
