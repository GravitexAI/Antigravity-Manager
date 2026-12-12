// [GravitexAI] 批量授权上号：一次生成多条授权链接，各自登录授权后，把回调地址一次性贴回来
import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { X, Copy, Check, Loader2 } from 'lucide-react';
import { request as invoke } from '../../utils/request';
import { listBusinessProjects } from '../../services/accountService';
import { showToast } from '../common/ToastContainer';
import { copyToClipboard } from '../../utils/clipboard';

interface LinkItem { state: string; url: string }
interface ResultItem { index: number; ok: boolean; email?: string | null; error?: string | null; note?: string | null }
interface CompleteResult {
    ok: number;
    failed: number;
    items: ResultItem[];
    project?: { applied?: number; failed?: number; errors?: string[] } | null;
}

export default function BatchOAuthDialog({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
    const [count, setCount] = useState(5);
    const [links, setLinks] = useState<LinkItem[]>([]);
    const [copied, setCopied] = useState<Set<number>>(new Set());
    const [callbacks, setCallbacks] = useState('');
    const [projectId, setProjectId] = useState('');
    const [projects, setProjects] = useState<string[]>([]);
    const [busy, setBusy] = useState(false);
    const [result, setResult] = useState<CompleteResult | null>(null);

    useEffect(() => {
        listBusinessProjects().then(p => setProjects(p || [])).catch(() => {});
    }, []);

    const generate = async () => {
        setBusy(true);
        try {
            const r = await invoke<{ links: LinkItem[] }>('batch_oauth_links', { count });
            setLinks(r.links || []);
            setCopied(new Set());
            setResult(null);
        } catch (e) {
            showToast(`生成失败：${e}`, 'error');
        } finally {
            setBusy(false);
        }
    };

    const copyOne = async (i: number) => {
        if (await copyToClipboard(links[i].url)) {
            setCopied(prev => new Set(prev).add(i));
        }
    };

    const copyAll = async () => {
        if (await copyToClipboard(links.map(l => l.url).join('\n'))) {
            setCopied(new Set(links.map((_, i) => i)));
            showToast(`已复制 ${links.length} 条链接（一行一条）`, 'success');
        }
    };

    const submit = async () => {
        const lines = callbacks.split('\n').map(s => s.trim()).filter(Boolean);
        if (lines.length === 0) {
            showToast('先把授权后的回调地址粘贴进来，一行一个', 'error');
            return;
        }
        setBusy(true);
        try {
            const r = await invoke<CompleteResult>('batch_oauth_complete', {
                inputs: lines,
                project_id: projectId.trim() || null,
            });
            setResult(r);
            onDone();
            showToast(`成功 ${r.ok} 个${r.failed ? `，失败 ${r.failed} 个` : ''}`, r.failed ? 'warning' : 'success');
        } catch (e) {
            showToast(`提交失败：${e}`, 'error');
        } finally {
            setBusy(false);
        }
    };

    const btn = 'px-3 py-1.5 rounded-lg text-xs font-semibold disabled:opacity-50';
    const pastedCount = callbacks.split('\n').filter(s => s.trim()).length;

    return createPortal(
        <div className="modal modal-open z-[100]" onClick={e => e.stopPropagation()}>
            <div className="modal-box max-w-3xl p-0 bg-white dark:bg-base-100">
                <div className="flex items-center justify-between px-5 py-3 border-b border-gray-100 dark:border-base-200">
                    <div>
                        <div className="text-sm font-bold text-gray-900 dark:text-white">批量授权上号</div>
                        <div className="text-xs text-gray-500">一次生成多条授权链接，每个 Google 账号用一条；全部授权完把回调地址一起贴回来</div>
                    </div>
                    <button type="button" className="p-1.5 rounded-full hover:bg-gray-100 dark:hover:bg-base-200 text-gray-500" onClick={onClose}>
                        <X className="w-4 h-4" />
                    </button>
                </div>

                <div className="px-5 py-4 space-y-5 max-h-[75vh] overflow-y-auto text-xs text-gray-700 dark:text-gray-300">
                    {/* 第 1 步 */}
                    <section>
                        <div className="font-bold text-gray-900 dark:text-gray-100 mb-2">第 1 步：生成授权链接</div>
                        <div className="flex items-center gap-2">
                            <span>要上几个号</span>
                            <input type="number" min={1} max={50} value={count}
                                onChange={e => setCount(Math.max(1, Math.min(50, Number(e.target.value) || 1)))}
                                className="w-20 px-2 py-1 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200 text-right" />
                            <button type="button" className={`${btn} bg-blue-600 text-white hover:bg-blue-700`} disabled={busy} onClick={generate}>
                                生成链接
                            </button>
                            {links.length > 0 && (
                                <button type="button" className={`${btn} border border-gray-200 hover:bg-gray-50 dark:border-base-300`} onClick={copyAll}>
                                    复制全部链接
                                </button>
                            )}
                        </div>
                        {links.length > 0 && (
                            <div className="mt-2 rounded-lg border border-gray-100 dark:border-base-200 divide-y divide-gray-50 dark:divide-base-200">
                                {links.map((l, i) => (
                                    <div key={l.state} className="flex items-center gap-2 px-3 py-1.5">
                                        <span className="w-8 text-gray-400">#{i + 1}</span>
                                        <code className="flex-1 truncate text-[11px] text-gray-500">{l.url}</code>
                                        <button type="button" onClick={() => copyOne(i)}
                                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md border border-gray-200 dark:border-base-300 hover:bg-gray-50">
                                            {copied.has(i) ? <Check className="w-3 h-3 text-emerald-600" /> : <Copy className="w-3 h-3" />}
                                            {copied.has(i) ? '已复制' : '复制'}
                                        </button>
                                    </div>
                                ))}
                            </div>
                        )}
                    </section>

                    {/* 第 2 步 */}
                    <section>
                        <div className="font-bold text-gray-900 dark:text-gray-100 mb-1">第 2 步：每个账号各用一条链接登录授权</div>
                        <ul className="list-disc pl-5 space-y-0.5 text-gray-500">
                            <li>每个 Google 账号用<b>无痕窗口</b>或单独的 Chrome 用户打开<b>一条</b>链接，登录后点"允许"</li>
                            <li>授权完浏览器会显示"无法访问 localhost"，这是正常的，把<b>地址栏整条链接</b>复制下来</li>
                            <li>链接 2 小时内有效，每条只能用一次；授权完的回调地址要在几分钟内提交</li>
                        </ul>
                    </section>

                    {/* 第 3 步 */}
                    <section>
                        <div className="font-bold text-gray-900 dark:text-gray-100 mb-2">第 3 步：把回调地址贴进来，一行一个</div>
                        <textarea
                            rows={6}
                            value={callbacks}
                            onChange={e => setCallbacks(e.target.value)}
                            placeholder={'http://localhost:8045/auth/callback?state=agmb_...&code=4/0A...\nhttp://localhost:8045/auth/callback?state=agmb_...&code=4/0A...'}
                            className="w-full px-3 py-2 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200 font-mono text-[11px]"
                        />
                        <div className="mt-2 flex flex-wrap items-center gap-2">
                            <span>企业项目 ID</span>
                            <input list="batch-oauth-projects" value={projectId} onChange={e => setProjectId(e.target.value)}
                                placeholder="不填则自动匹配已登记的项目"
                                className="w-64 px-2 py-1 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200" />
                            <datalist id="batch-oauth-projects">
                                {projects.map(p => <option key={p} value={p} />)}
                            </datalist>
                            <button type="button" className={`${btn} bg-emerald-600 text-white hover:bg-emerald-700 inline-flex items-center gap-1`}
                                disabled={busy || pastedCount === 0} onClick={submit}>
                                {busy && <Loader2 className="w-3 h-3 animate-spin" />}
                                提交（{pastedCount} 条）
                            </button>
                        </div>
                        <div className="mt-1 text-[11px] text-gray-400">同一组织的号填同一个项目 ID；新组织第一次上号必须手填（找组织管理员要）</div>
                    </section>

                    {/* 结果 */}
                    {result && (
                        <section>
                            <div className="font-bold text-gray-900 dark:text-gray-100 mb-2">
                                结果：成功 {result.ok} 个，失败 {result.failed} 个
                                {result.project && typeof result.project.applied === 'number' && (
                                    <span className="ml-2 font-normal text-gray-500">
                                        企业项目已设置 {result.project.applied} 个{result.project.failed ? `，失败 ${result.project.failed} 个` : ''}
                                    </span>
                                )}
                            </div>
                            <div className="rounded-lg border border-gray-100 dark:border-base-200 divide-y divide-gray-50 dark:divide-base-200">
                                {result.items.map(it => (
                                    <div key={it.index} className="flex items-start gap-2 px-3 py-1.5">
                                        <span className="w-10 text-gray-400">第 {it.index} 行</span>
                                        {it.ok
                                            ? <span className="text-emerald-600">✓ {it.email}{it.note && <span className="ml-2 text-amber-600">（{it.note}）</span>}</span>
                                            : <span className="text-rose-600">✗ {it.error}</span>}
                                    </div>
                                ))}
                            </div>
                            {result.project?.errors && result.project.errors.length > 0 && (
                                <div className="mt-2 text-[11px] text-amber-700">
                                    项目设置失败：{result.project.errors.join('；')}（到这个号的「详情 → GCP Project ID」手动设置）
                                </div>
                            )}
                        </section>
                    )}
                </div>
            </div>
            <div className="modal-backdrop bg-black/40" onClick={onClose}></div>
        </div>,
        document.body,
    );
}
