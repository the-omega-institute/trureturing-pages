import copy
from http.client import IncompleteRead
import io
import json
from pathlib import Path
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

from lib.research_translations import (
    FIELDS, MODEL, POLICY, REVIEW_CONTEXT, SOURCE_SCHEMA, ModelClient, admitted_cache, admit_source_cache, build_source,
    canonical, digest, empty_cache, protect,
    restore, segments, source_item, source_candidates, mask_candidate, translate_batch, translate_source, translate_with_recovery,
    validate_cache, validate_source, fetch_cache, published_source,
)


def example():
    story = {key: '' for key in FIELDS}
    story.update(headline='A uniform bound', finding=r'For every $n>5040$, the bound $H(n)<\tau(n)$ holds.',
                 boundary='The assertion for unitary maps remains open.', binding='b'*64)
    item = source_item({'id':'a-bound','kind':'proved'}, story, 'A uniform bound')
    return {'schema_version':SOURCE_SCHEMA,'policy':POLICY,'source_commit':'a'*40,
            'truth_release_digest':'sha256:'+'a'*64,'source_set_digest':digest([item]),'results':[item]}


class Client:
    def __init__(self, reject=False):self.calls=[];self.reject=reject
    def complete(self,messages,review=False):
        self.calls.append(review)
        if review:
            return ({'passed':not self.reject,'issues':[] if not self.reject else [{'field':'finding','reason':'Quantifier changed'}]},
                    {'model':'test-reviewer','response_digest':'sha256:'+'d'*64})
        source=json.loads(messages[-1]['content'])['strings']
        translated={key: text.replace('For every','对每个').replace('the bound','这个界').replace('holds.','成立。')
                    .replace('The assertion for unitary maps remains open.','关于酉映射的断言仍未解决。')
                    .replace('A uniform bound','一个一致的界') for key,text in source.items()}
        return {'translations':translated},{'model':'test-translator','response_digest':'sha256:'+'c'*64}


class PublishedSourceTests(unittest.TestCase):
    def test_span_modifier_preserves_positive_span_and_actual_negative_values(self):
        original = 'For a hypothetical span-39 coloring'
        target = '假设存在一种跨度为 39 的染色'
        mask_candidate(original, target)
        with self.assertRaises(ValueError):
            mask_candidate(original, target.replace('39', '-39'))
        with self.assertRaises(ValueError):
            mask_candidate('A value of -39', '值为 39')

    def test_sum_number_modifier_cannot_become_a_negative_block_sum(self):
        original='Use two copies of the sum-3 rectangles.'
        good='使用两份块和为 3 的矩形。'
        mask_candidate(original,good)
        with self.assertRaises(ValueError):mask_candidate(original,good.replace('3','-3'))

    def test_mutually_consistent_old_cdn_views_cannot_satisfy_new_release_dispatch(self):
        old = example()
        new = {**old, 'truth_release_digest':'sha256:'+'b'*64, 'source_commit':'b'*40}
        views = [old, {'source_commit':old['source_commit'],'release_digest':old['truth_release_digest']},
                 new, {'source_commit':new['source_commit'],'release_digest':new['truth_release_digest']}]
        with patch('time.time_ns', side_effect=[1,2]), patch('time.sleep') as pause:
            fetch = lambda url: views.pop(0)
            actual = published_source('https://example.org/',new['truth_release_digest'],fetch=fetch,pause=pause)
        self.assertEqual(actual,new)
        pause.assert_called_once_with(10)

    def test_stale_or_mixed_cdn_views_fail_after_bounded_read_only_wait(self):
        old = example()
        for manifest in ({'source_commit':old['source_commit'],'release_digest':old['truth_release_digest']},
                         {'source_commit':'c'*40,'release_digest':'sha256:'+'b'*64}):
            with self.subTest(manifest=manifest), patch('time.sleep') as pause:
                responses = [old,manifest]*6
                with self.assertRaisesRegex(ValueError,'no model work started'):
                    published_source('https://example.org/','sha256:'+'b'*64,fetch=lambda url:responses.pop(0),pause=pause)
                self.assertEqual(pause.call_count,5)
                self.assertEqual(responses,[])

    def test_manual_current_source_still_requires_source_manifest_agreement(self):
        source=example()
        responses=[source,{'source_commit':source['source_commit'],'release_digest':source['truth_release_digest']}]
        self.assertEqual(published_source('https://example.org/',fetch=lambda url:responses.pop(0)),source)
        with self.assertRaisesRegex(ValueError,'Invalid expected'):
            published_source('https://example.org/','not-a-release',fetch=lambda url:self.fail('must not fetch'))


class ResearchTranslationTests(unittest.TestCase):
    def test_conditions_in_quoted_math_translate_without_rewriting_program_syntax(self):
        for source, target in [
                (r'`\item $\{0,1,2\}$ if $b\ne1$ and $a=1$`', r'`\item $\{0,1,2\}$ 若 $b\ne1$ 且 $a=1$`'),
                ('`B = Lin{L : L ⊂ {1,…,k} and |L| ≤ q}`', '`B = Lin{L : L ⊂ {1,…,k} 且 |L| ≤ q}`'),
                (r'$\min_{i,j\text{ distinct}} f(i,j)$', r'$\min_{i,j\text{ 两两不同}} f(i,j)$')]:
            masked, literals = protect(source)
            self.assertEqual(restore(masked, literals), source)
            self.assertEqual(restore(mask_candidate(source, target), literals), target)
            with self.assertRaisesRegex(ValueError, 'English prose inside'):
                mask_candidate(source, source)
        program = '`if x ≤ y then x else y`'
        self.assertEqual(list(protect(program)[1].values()), [program])

    def test_old_review_cannot_admit_untranslated_exposed_formula_prose(self):
        source = example(); item = source['results'][0]
        item['fields']['question'] = '`B = Lin{L : L ⊂ {1,…,k} and |L| ≤ q}`'
        item['source_digest'] = digest({'policy': POLICY, **{k: item[k] for k in ['id', 'kind', 'source_binding', 'fields']}})
        source['source_set_digest'] = digest(source['results'])
        class MathWords(Client):
            def complete(self, messages, review=False):
                response, receipt = super().complete(messages, review)
                if not review:
                    response['translations'] = {k: v.replace('and', '且') for k, v in response['translations'].items()}
                return response, receipt
        cache = {**empty_cache(), 'entries': translate_batch(source['results'], MathWords(), source)}
        entry = cache['entries'][item['source_digest']]
        entry['fields']['question'] = item['fields']['question']
        entry['segments'] = {k: segments(v) for k, v in entry['fields'].items()}
        entry['content_digest'] = digest({'fields': entry['fields'], 'segments': entry['segments']})
        entry['review']['content_digest'] = entry['content_digest']
        self.assertEqual(admit_source_cache(source, cache)['entries'], {})

    def test_inline_code_provenance_translates_without_changing_the_formula(self):
        source = '`a(n) = A323884(25*n). [Conjectured by Sequence Machine in 2026]`'
        target = '`a(n) = A323884(25*n). [由 Sequence Machine 于 2026 年提出此猜想]`'
        masked, literals = protect(source)
        self.assertIn('Conjectured by Sequence Machine in', masked)
        self.assertNotIn('2026', masked)
        self.assertEqual(restore(masked, literals), source)
        self.assertEqual(restore(mask_candidate(source, target), literals), target)
        with self.assertRaisesRegex(ValueError, 'source literal'):
            mask_candidate(source, target.replace('25*n', '26*n'))
        for code in ['`array[index]`', '`iterate F (n+1) x`', '```a(n) [Conjectured by X]```']:
            self.assertEqual(list(protect(code)[1].values()), [code])

    def test_inline_math_line_wrap_does_not_capture_adjacent_english_prose(self):
        formula = '$\\nu\\frac{c+\\nu}{2}\\leq N_2(\\sigma)\\leq\n\\frac{\\nu}{2}$'
        source = 'The bound ' + formula + ' holds for all states $\\sigma$ with fixed negativity $N(\\sigma)=\\nu$.'
        target = '不等式 ' + formula + ' 对所有态 $\\sigma$ 成立，其中固定的负性为 $N(\\sigma)=\\nu$。'
        masked, literals = protect(source)
        self.assertIn(formula, literals.values())
        self.assertIn('holds for all states', masked)
        self.assertIn('with fixed negativity', masked)
        self.assertEqual(restore(masked, literals), source)
        self.assertEqual(restore(mask_candidate(source, target), literals), target)

    def test_multiline_inline_math_retains_formula_prose_translation_boundaries(self):
        source = 'For $x>0,\n\\text{for all }y$, the bound holds.'
        target = '对于 $x>0,\n\\text{对所有 }y$，这个界成立。'
        masked, literals = protect(source)
        self.assertIn('for all ', masked)
        self.assertEqual(restore(mask_candidate(source, target), literals), target)
        with self.assertRaisesRegex(ValueError, 'source literal'):
            mask_candidate(source, target.replace('x>0', 'x>=0'))

    def test_formula_only_field_can_remain_verbatim_after_independent_review(self):
        source = example(); item = source['results'][0]
        formula = 'D(r,c,2) = 2c²r² − 2(cr² + c²r) + ½(r² + c²) − 22cr + (59/2)(c + r) − 30; r, c ≥ 3.'
        item['fields']['question'] = formula
        item['source_digest'] = digest({'policy': POLICY, **{k: item[k] for k in ['id', 'kind', 'source_binding', 'fields']}})
        source['source_set_digest'] = digest(source['results'])
        client = Client()
        accepted = translate_batch(source['results'], client, source)
        self.assertEqual(client.calls, [False, True])
        self.assertEqual(accepted[item['source_digest']]['fields']['question'], formula)

    def test_untranslated_explanatory_paragraph_still_fails_admission(self):
        source = example(); item = source['results'][0]
        item['fields']['question'] = 'This mathematical result determines every coefficient of the proposed sequence.'
        item['source_digest'] = digest({'policy': POLICY, **{k: item[k] for k in ['id', 'kind', 'source_binding', 'fields']}})
        source['source_set_digest'] = digest(source['results'])
        client = Client()
        with self.assertRaisesRegex(ValueError, 'English paragraph'):
            translate_batch(source['results'], client, source)
        self.assertEqual(client.calls, [False])

    def test_formula_prose_translates_while_formula_structure_is_preserved(self):
        for source, target in [
                (r'$$D\text{ is inner}\Longleftrightarrow p^{-e}C\in\mathbb Z^N$$',
                 r'$$D\text{ 为内导子}\Longleftrightarrow p^{-e}C\in\mathbb Z^N$$'),
                (r'$f(x)>1\qquad\text{for every real }x\leq-1$',
                 r'$f(x)>1\qquad\text{对每个实数 }x\leq-1$'),
                (r'$f(d)=\begin{cases}d^2&\text{for }d\text{ even,}\\d^3&\text{for }d\text{ odd.}\end{cases}$',
                 r'$f(d)=\begin{cases}d^2&\text{当 }d\text{ 为偶数时，}\\d^3&\text{当 }d\text{ 为奇数时。}\end{cases}$')]:
            masked, literals = protect(source)
            self.assertEqual(restore(masked, literals), source)
            self.assertEqual(restore(mask_candidate(source, target), literals), target)
        with self.assertRaisesRegex(ValueError, 'source literal'):
            mask_candidate(r'$f(x)>1\text{ for all states}$', r'$f(x)\ge1\text{ 对所有态}$')

    def test_tex_identifiers_variables_and_nested_content_stay_verbatim(self):
        for source in [r'$\text{rank}(A)=1$', r'$\text{for all x} f(x)>0$',
                       r'$\text{for $n>0$}f(n)>0$', r'`D\text{ is inner}`']:
            masked, literals = protect(source)
            self.assertEqual(restore(masked, literals), source)
            self.assertNotIn(' is inner', masked)
            self.assertNotIn('for all x', masked)
            self.assertNotIn('rank', masked)

    def test_generation_can_translate_formula_text_and_still_requires_review(self):
        source = example(); item = source['results'][0]
        item['fields']['question'] = r'$D\text{ is inner}\Longleftrightarrow C\in\mathbb Z^N$'
        item['source_digest'] = digest({'policy': POLICY, **{k: item[k] for k in ['id', 'kind', 'source_binding', 'fields']}})
        source['source_set_digest'] = digest(source['results'])
        class FormulaClient(Client):
            def complete(self, messages, review=False):
                response, receipt = super().complete(messages, review)
                if not review:
                    response['translations'] = {k: v.replace(' is inner', ' 为内导子')
                                                for k, v in response['translations'].items()}
                return response, receipt
        client = FormulaClient()
        accepted = translate_batch(source['results'], client, source)
        self.assertEqual(client.calls, [False, True])
        entry = accepted[item['source_digest']]
        self.assertEqual(entry['fields']['question'], r'$D\text{ 为内导子}\Longleftrightarrow C\in\mathbb Z^N$')
        self.assertTrue(any(p['kind'] == 'math' and '为内导子' in p['text'] for p in entry['segments']['question']))

    def test_word_number_joiners_are_not_forced_to_be_negative_values(self):
        for source,target in [('order-812','812 阶'),('period-43','周期为 43'),
                              ('revision-59','第 59 次修订'),('type-4c','4c 型'),
                              ('3-by-3','3×3'),('Spin-1','自旋为 1')]:
            masked,literals=protect(source)
            self.assertEqual(restore(masked,literals),source)
            self.assertTrue(all(not value.startswith('-') for value in literals.values()),source)
            self.assertEqual(restore(mask_candidate(source,target),literals),target)
        with self.assertRaisesRegex(ValueError,'joining hyphen'):
            mask_candidate('order-812','-812 阶')
        with self.assertRaisesRegex(ValueError,'joining hyphen'):
            mask_candidate('Spin-1','自旋−1')
        self.assertEqual(restore(mask_candidate('rank-1','rank-1'),protect('rank-1')[1]),'rank-1')

    def test_true_minus_signs_math_variables_and_verbatim_formulas_stay_protected(self):
        for source in ['n-1','ell-1','kappa-1','pq-1',r'\tau-1','n=-812','n=−812',
                       r'$rank-1$', '`order-812`']:
            masked,literals=protect(source)
            self.assertEqual(restore(masked,literals),source)
            self.assertTrue(any('-' in value or '−' in value for value in literals.values()),source)

    def test_incompatible_cached_sign_is_revoked_until_correction(self):
        source=example();item=source['results'][0]
        item['fields']['headline']='A rank-1 bound';item['fields']['formal_title']='A rank-1 bound'
        item['source_digest']=digest({'policy':POLICY,**{k:item[k] for k in ['id','kind','source_binding','fields']}})
        source['source_set_digest']=digest(source['results'])
        class TranslateRank(Client):
            def complete(self,messages,review=False):
                response,receipt=super().complete(messages,review)
                if not review:
                    response['translations']={k:v.replace('A rank-','一个秩为 ').replace(' bound','的界')
                                              for k,v in response['translations'].items()}
                return response,receipt
        valid={**empty_cache(),'entries':translate_batch(source['results'],TranslateRank(),source)}
        bad=copy.deepcopy(valid);entry=bad['entries'][item['source_digest']]
        for field in ['headline','formal_title']:entry['fields'][field]=entry['fields'][field].replace(' 1',' -1')
        entry['segments']={k:segments(v) for k,v in entry['fields'].items()}
        entry['content_digest']=digest({'fields':entry['fields'],'segments':entry['segments']})
        entry['review']['content_digest']=entry['content_digest']
        candidates=source_candidates(source,bad)
        self.assertEqual(admitted_cache({**empty_cache(),'entries':candidates})['entries'],{})
        self.assertEqual(admit_source_cache(source, bad)['entries'], {})
        self.assertEqual(admit_source_cache(source, valid), valid)
        self.assertEqual(candidates[item['source_digest']]['review']['previous_source_context'],REVIEW_CONTEXT)
        current,stats=translate_source(source,bad,TranslateRank())
        self.assertEqual(stats['pending'],0)
        self.assertEqual(current['entries'][item['source_digest']]['fields']['headline'],valid['entries'][item['source_digest']]['fields']['headline'])

    def test_page_projection_rechecks_cache_against_its_exported_source(self):
        from lib.reading_views import apply_reading_views
        import tempfile
        source = example()
        cache = {**empty_cache(), 'entries': translate_batch(source['results'], Client(), source)}
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp)
            path = output / 'assets/locales/research.zh-CN.v1.json'
            path.parent.mkdir(parents=True)
            path.write_bytes(canonical(cache))
            # An English source change invalidates the old translation even if its review is valid.
            item = source['results'][0]
            item['fields']['finding'] += ' The strengthened bound is strict.'
            item['source_digest'] = digest({'policy': POLICY, **{k: item[k] for k in ['id', 'kind', 'source_binding', 'fields']}})
            source['source_set_digest'] = digest(source['results'])
            with patch('lib.research_translations.build_source', return_value=source):
                apply_reading_views(output, {}, [])
            self.assertEqual(json.loads(path.read_text())['entries'], {})
            self.assertEqual(json.loads((output / 'assets/research-translation-source.v1.json').read_text()), source)

    def test_generation_and_review_receive_complete_unmasked_definitions(self):
        source=example()
        item=source['results'][0]
        item['fields']['question']='Here `H(n) = sum 1/(d_j-d_i)` defines the reciprocal of each divisor difference.'
        item['source_digest']=digest({'policy':POLICY,**{k:item[k] for k in ['id','kind','source_binding','fields']}})
        source['source_set_digest']=digest(source['results'])
        self_test=self
        class InspectContext(Client):
            def complete(self,messages,review=False):
                request=json.loads(messages[-1]['content'])
                row=request['results'][0]
                if review:
                    self_test.assertEqual(row['english'],item['fields'])
                    self_test.assertIn('1/(d_j-d_i)',row['english']['question'])
                    self_test.assertIn('$n>5040$',row['chinese']['finding'])
                    self_test.assertNotIn('__LITERAL_',json.dumps(row))
                    self_test.assertEqual(row['verbatim_literals']['question'], ['`H(n) = sum 1/(d_j-d_i)`'])
                    self_test.assertNotIn('reciprocal', ''.join(row['verbatim_literals']['question']))
                else:
                    self_test.assertEqual(row['original'],item['fields'])
                    self_test.assertIn('__LITERAL_',request['strings'][row['fields']['finding']])
                return super().complete(messages,review)
        # This client only translates the surrounding English needed by this fixture.
        class TranslateQuestion(InspectContext):
            def complete(self,messages,review=False):
                response,receipt=super().complete(messages,review)
                if not review:
                    response['translations']={k:v.replace('Here ','这里 ').replace(
                        ' defines the reciprocal of each divisor difference.',' 定义每个约数之差的倒数。')
                        for k,v in response['translations'].items()}
                return response,receipt
        accepted=translate_batch(source['results'],TranslateQuestion(),source)
        self.assertEqual(accepted[item['source_digest']]['review']['source_context'],REVIEW_CONTEXT)

    def test_legacy_candidates_are_rereviewed_without_regeneration(self):
        source=example()
        legacy={**empty_cache(),'entries':translate_batch(source['results'],Client(),source)}
        for entry in legacy['entries'].values():entry['review'].pop('source_context')
        self.assertEqual(admitted_cache(legacy)['entries'],{})
        client=Client()
        current,stats=translate_source(source,legacy,client)
        self.assertEqual(client.calls,[True])
        self.assertEqual(stats['pending'],0)
        self.assertEqual(len(admitted_cache(current)['entries']),1)
        self.assertEqual(next(iter(current['entries'].values()))['fields'],next(iter(legacy['entries'].values()))['fields'])
        client=Client()
        same,stats=translate_source(source,current,client)
        self.assertEqual(same,current)
        self.assertFalse(stats['changed'])
        self.assertEqual(client.calls,[])

    def test_rejected_legacy_candidate_is_corrected_and_independently_reviewed(self):
        source=example()
        legacy={**empty_cache(),'entries':translate_batch(source['results'],Client(),source)}
        for entry in legacy['entries'].values():entry['review'].pop('source_context')
        class InitiallyRejected(Client):
            def complete(self,messages,review=False):
                self.reject=review and self.calls.count(True)==0
                return super().complete(messages,review)
        client=InitiallyRejected()
        current,stats=translate_source(source,legacy,client)
        self.assertEqual(client.calls,[True,False,True])
        self.assertEqual(stats['pending'],0)
        self.assertEqual(len(admitted_cache(current)['entries']),1)

    def test_interrupted_rereview_preserves_candidate_without_admitting_it(self):
        source=example()
        legacy={**empty_cache(),'entries':translate_batch(source['results'],Client(),source)}
        for entry in legacy['entries'].values():entry['review'].pop('source_context')
        class Interrupted(Client):
            def complete(self,*args,**kwargs):raise IncompleteRead(b'')
        current,stats=translate_source(source,legacy,Interrupted())
        self.assertEqual(current,legacy)
        self.assertEqual(stats['pending'],1)
        self.assertEqual(admitted_cache(current)['entries'],{})

    def test_cached_candidate_still_needs_exact_source_literals(self):
        source=example()
        legacy={**empty_cache(),'entries':translate_batch(source['results'],Client(),source)}
        entry=next(iter(legacy['entries'].values()))
        entry['review'].pop('source_context')
        entry['fields']['finding']=entry['fields']['finding'].replace('5040','1')
        entry['segments']={k:segments(v) for k,v in entry['fields'].items()}
        entry['content_digest']=digest({'fields':entry['fields'],'segments':entry['segments']})
        entry['review']['content_digest']=entry['content_digest']
        validate_cache(legacy)
        client=Client()
        current,stats=translate_source(source,legacy,client)
        self.assertEqual(client.calls,[False,True])
        self.assertEqual(stats['pending'],0)
        self.assertIn('5040',next(iter(current['entries'].values()))['fields']['finding'])

    def test_pages_reads_only_receipts_with_full_source_context(self):
        source=example()
        legacy={**empty_cache(),'entries':translate_batch(source['results'],Client(),source)}
        for entry in legacy['entries'].values():entry['review'].pop('source_context')
        with patch('lib.research_translations.read_json_url',return_value=legacy):
            self.assertEqual(fetch_cache('owner/pages'),empty_cache())
            self.assertEqual(fetch_cache('owner/pages',include_candidates=True),legacy)

    def test_interrupted_stream_is_retried_without_reusing_partial_output(self):
        def event(text):
            return ('data: '+json.dumps({'model':MODEL,'choices':[{'delta':{'content':text}}]})+'\n').encode()
        class Interrupted(io.BytesIO):
            headers={'Content-Type':'text/event-stream'}
            def __iter__(self):
                yield event('{"ok":')
                raise IncompleteRead(b'')
        complete=io.BytesIO(event('{"ok":true}')+b'data: [DONE]\n')
        complete.headers={'Content-Type':'text/event-stream'}
        with patch('lib.research_translations.urlopen',side_effect=[Interrupted(),complete]) as request, \
                patch('lib.research_translations.time.sleep'):
            value,receipt=ModelClient('test-only').complete([])
        self.assertEqual(value,{'ok':True})
        self.assertEqual(request.call_count,2)
        self.assertEqual(receipt['model'],MODEL)

    def test_one_broken_batch_cannot_discard_other_accepted_checkpoints(self):
        source=example()
        other=copy.deepcopy(source['results'][0]);other['id']='another-bound'
        other['source_digest']=digest({'policy':POLICY,**{k:other[k] for k in ['id','kind','source_binding','fields']}})
        source['results'].append(other);source['source_set_digest']=digest(source['results'])
        accepted=translate_batch([other],Client(),source)
        def simulate(items,*args):
            if items[0]['id']=='a-bound':raise IncompleteRead(b'')
            return accepted
        checkpoints=[]
        with patch('lib.research_translations.translate_with_recovery',side_effect=simulate):
            cache,stats=translate_source(source,empty_cache(),Client(),batch_size=1,checkpoint=checkpoints.append)
        self.assertEqual(cache['entries'],accepted)
        self.assertEqual(checkpoints[-1],cache)
        self.assertEqual(stats['failed'],['a-bound'])
        self.assertEqual(stats['pending'],1)

    def test_interrupted_individual_retry_retains_its_accepted_sibling(self):
        source=example()
        other=copy.deepcopy(source['results'][0]);other['id']='another-bound'
        other['source_digest']=digest({'policy':POLICY,**{k:other[k] for k in ['id','kind','source_binding','fields']}})
        source['results'].append(other);source['source_set_digest']=digest(source['results'])
        accepted=translate_batch([source['results'][0]],Client(),source)
        def simulate(items,*args):
            if len(items)>1:raise ValueError('Rejected batch')
            if items[0]['id']=='another-bound':raise IncompleteRead(b'')
            return accepted
        with patch('lib.research_translations.translate_batch',side_effect=simulate):
            self.assertEqual(translate_with_recovery(source['results'],Client(),source),accepted)

    def test_literal_repair_receives_the_candidate_and_exact_missing_tokens(self):
        class CorruptOnce(Client):
            def complete(self,messages,review=False):
                request=json.loads(messages[-1]['content'])
                if not review and self.calls:
                    feedback=request['previous_attempt_issues']
                    issue=feedback['issues'][0]
                    self_test.assertIn(issue['key'],feedback['previous_translations'])
                    self_test.assertTrue(issue['required_literals'])
                    self_test.assertEqual(request['results'][0]['id'],example()['results'][0]['source_digest'])
                response,receipt=super().complete(messages,review)
                if not review and len(self.calls)==1:
                    for key,value in response['translations'].items():
                        _,literals=protect(example()['results'][0]['fields']['finding'])
                        token=next(iter(literals))
                        if token in value:
                            response['translations'][key]=value.replace(token,'')
                return response,receipt
        self_test=self
        client=CorruptOnce()
        accepted=translate_with_recovery(example()['results'],client,example())
        self.assertEqual(len(accepted),1)
        self.assertEqual(client.calls,[False,False,True])

    def test_unavailable_cache_cannot_be_mistaken_for_an_empty_initial_cache(self):
        with patch('lib.research_translations.read_json_url',side_effect=OSError('offline')):
            with self.assertRaisesRegex(ValueError,'refusing to replace'):
                fetch_cache('owner/pages','https://example.org')
        missing=HTTPError('https://example.org',404,'Missing',{},None)
        with patch('lib.research_translations.read_json_url',side_effect=missing):
            self.assertEqual(fetch_cache('owner/pages','https://example.org'),empty_cache())

    def test_formulas_identifiers_numerals_and_order_are_preserved(self):
        text=r'For $n>5040$, c0 = 1 and $H(n)<\tau(n)$; https://example.org/1989.'
        masked,literals=protect(text)
        self.assertEqual(restore(masked,literals),text)
        first=next(iter(literals))
        for bad in [masked.replace(first,''),masked+first,masked+' 42']:
            with self.assertRaises(ValueError):restore(bad,literals)
        keys=list(literals)
        with self.assertRaises(ValueError):restore(' '.join(reversed(keys)),literals)

    def test_cache_admission_needs_fidelity_review_and_integrity(self):
        source=example();item=source['results'][0]
        accepted=translate_batch([item],Client(),source)
        cache={**empty_cache(),'entries':accepted}
        validate_cache(cache)
        entry=accepted[item['source_digest']]
        self.assertIn('$n>5040$',entry['fields']['finding'])
        self.assertIn('仍未解决',entry['fields']['boundary'])
        self.assertTrue(any(p['kind']=='math' for p in entry['segments']['finding']))
        for change in [lambda e:e['fields'].update(finding='假的结论'),
                       lambda e:e['review'].update(passed=False),
                       lambda e:e['review'].update(source_digest='sha256:'+'e'*64),
                       lambda e:e['segments']['finding'].append({'kind':'html','text':'<script>bad()</script>'})]:
            bad=copy.deepcopy(cache);change(bad['entries'][item['source_digest']])
            with self.assertRaises(ValueError):validate_cache(bad)

    def test_semantic_rejection_cannot_be_published(self):
        with self.assertRaisesRegex(ValueError,'fidelity review'):
            translate_batch(example()['results'],Client(reject=True),example())

    def test_rejected_batch_is_isolated_and_rechecked_before_admission(self):
        class InitiallyRejected(Client):
            def complete(self,messages,review=False):
                # Reject the first review, then accept independently checked retries.
                self.reject=review and self.calls.count(True)==0
                return super().complete(messages,review)
        source=example()
        row=copy.deepcopy(source['results'][0]);row['id']='another-bound'
        row['source_digest']=digest({'policy':POLICY,**{k:row[k] for k in ['id','kind','source_binding','fields']}})
        source['results'].append(row);source['source_set_digest']=digest(source['results'])
        client=InitiallyRejected()
        cache,stats=translate_source(source,empty_cache(),client)
        self.assertEqual(stats['pending'],0)
        self.assertEqual(len(cache['entries']),2)
        self.assertEqual(client.calls.count(True),3)

    def test_rebuild_reuses_unchanged_text_and_source_changes_invalidate_it(self):
        source=example();client=Client()
        cache,stats=translate_source(source,empty_cache(),client)
        self.assertTrue(stats['changed']);self.assertEqual(stats['pending'],0)
        calls=len(client.calls)
        same,stats=translate_source(source,cache,client)
        self.assertEqual(same,cache);self.assertFalse(stats['changed']);self.assertEqual(len(client.calls),calls)
        changed=copy.deepcopy(source)
        row=changed['results'][0];row['source_binding']='e'*64
        row['source_digest']=digest({'policy':POLICY,**{k:row[k] for k in ['id','kind','source_binding','fields']}})
        changed['source_set_digest']=digest(changed['results'])
        new,stats=translate_source(changed,cache,client)
        self.assertEqual(stats['pending'],0)
        self.assertNotIn(source['results'][0]['source_digest'],new['entries'])

    def test_changed_raw_text_cannot_reuse_its_original_source_digest(self):
        source=example();source['results'][0]['fields']['finding']='A different theorem.'
        source['source_set_digest']=digest(source['results'])
        with self.assertRaises(ValueError):validate_source(source)

    def test_html_is_only_text_and_math_is_a_typed_node(self):
        parts=segments(r'中文 <img src=x onerror=bad()> 与 $n>5040$。')
        self.assertEqual({p['kind'] for p in parts},{'text','math'})
        self.assertTrue(any('<img' in p['text'] for p in parts))
        self.assertEqual(next(p['text'] for p in parts if p['kind']=='math'),'n>5040')

    def test_workflow_uses_published_pages_and_no_source_write(self):
        import yaml
        root=Path(__file__).resolve().parents[1]
        workflow=yaml.load((root/'.github/workflows/research-translations.yml').read_text(),Loader=yaml.BaseLoader)
        self.assertEqual(set(workflow['on']),{'workflow_dispatch','schedule','pull_request'})
        self.assertIn("refs/heads/dev",workflow['jobs']['prepare']['if'])
        pages=yaml.load((root/'.github/workflows/pages.yml').read_text(),Loader=yaml.BaseLoader)
        dispatch=pages['jobs']['request-translations']
        self.assertEqual(dispatch['needs'],['prepare','deploy'])
        self.assertIn("needs.deploy.result == 'success'",dispatch['if'])
        self.assertEqual(dispatch['permissions'],{'actions':'write','contents':'read'})
        self.assertIn('gh workflow run research-translations.yml',dispatch['steps'][0]['run'])
        self.assertEqual(dispatch['steps'][0]['env']['EXPECTED_RELEASE_DIGEST'],'${{ needs.prepare.outputs.release_digest }}')
        self.assertIn('expected_release_digest=$EXPECTED_RELEASE_DIGEST',dispatch['steps'][0]['run'])
        text=(root/'.github/workflows/research-translations.yml').read_text()
        self.assertNotIn('git push',text)
        self.assertIn('RESEARCH_TRANSLATION_API_KEY',text)
        self.assertIn('refresh_current=true',text)


if __name__=='__main__':unittest.main()
