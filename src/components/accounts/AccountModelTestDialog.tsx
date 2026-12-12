// [GravitexAI] 账号模型测试弹窗：参照 gravitex 渠道管理的"测试"，按模型逐个或批量测这个号能不能调通
import { useMemo, useState } from 'react';
import { createPortal } from 'react-dom';
import { X, Play, Loader2, CheckCircle2, XCircle } from 'lucide-react';
import { Account } from '../../types/account';
import { request as invoke } from '../../utils/request';
import { isSupportedDisplayModel } from '../../utils/quotaDisplay';

interface AccountModelTestDialogProps {
    account: Account;
    onClose: () => void;
}

interface TestResult {
    loading: boolean;
    success?: boolean;
    message?: string;
    durationMs?: number;
    status?: number;
}

export default function AccountModelTestDialog({ account, onClose }: AccountModelTestDialogProps) {
    const [results, setResults] = useState<Record<string, TestResult>>({});
    const [testingAll, setTestingAll] = useState(false);
    const [filter, setFilter] = useState('');

    // 这个号能调的模型（以最近一次刷新为准，去掉网关不支持的）
    const models = useMemo(
        () =>
            Array.from(new Set((account.quota?.models || []).map(m => (m.name || '').trim())))
                .filter(name => name && isSupportedDisplayModel(name))
                .sort((a, b) => a.localeCompare(b)),
        [account.quota?.models],
    );
    const shown = models.filter(m => !filter.trim() || m.includes(filter.trim().toLowerCase()));

    const testOne = async (model: string) => {
        setResults(prev => ({ ...prev, [model]: { loading: true } }));
        try {
            const res = await invoke<{ success: boolean; message: string; duration_ms?: number; status?: number }>(
                'test_model_connectivity',
                { model, targetAccountId: account.id },
            );
            setResults(prev => ({
                ...prev,
                [model]: { loading: false, success: res.success, message: res.message, durationMs: res.duration_ms, status: res.status },
            }));
        } catch (err) {
            setResults(prev => ({ ...prev, [model]: { loading: false, success: false, message: String(err) } }));
        }
    };

    const testAll = async () => {
        setTestingAll(true);
        // 逐个测，避免一次打太多并发被上游限流
        for (const model of shown) {
            await testOne(model);
        }
        setTestingAll(false);
    };

    const okCount = shown.filter(m => results[m]?.success).length;
    const failCount = shown.filter(m => results[m] && !results[m].loading && !results[m].success).length;

    return createPortal(
        <div className="modal modal-open z-[100]" onClick={e => e.stopPropagation()}>
            <div className="modal-box max-w-2xl p-0 overflow-hidden bg-white dark:bg-base-100">
                <div className="flex items-center justify-between px-5 py-3 border-b border-gray-100 dark:border-base-200">
                    <div>
                        <div className="text-sm font-bold text-gray-900 dark:text-white">模型测试</div>
                        <div className="text-xs text-gray-500">{account.email}（直接用这个号调用，不走号池调度）</div>
                    </div>
                    <button type="button" className="p-1.5 rounded-full hover:bg-gray-100 dark:hover:bg-base-200 text-gray-500" onClick={onClose}>
                        <X className="w-4 h-4" />
                    </button>
                </div>

                <div className="flex items-center gap-2 px-5 py-2.5 border-b border-gray-100 dark:border-base-200">
                    <input
                        className="flex-1 px-2 py-1 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200 text-xs outline-none focus:border-blue-400"
                        placeholder="筛选模型，如 carbon"
                        value={filter}
                        onChange={e => setFilter(e.target.value)}
                    />
                    <span className="text-[11px] text-gray-500 whitespace-nowrap">
                        共 {shown.length} 个 · 成功 {okCount} · 失败 {failCount}
                    </span>
                    <button
                        type="button"
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-xs font-semibold bg-blue-600 text-white hover:bg-blue-700 disabled:opacity-50"
                        disabled={testingAll || shown.length === 0}
                        onClick={testAll}
                    >
                        {testingAll ? <Loader2 className="w-3 h-3 animate-spin" /> : <Play className="w-3 h-3" />}
                        全部测试
                    </button>
                </div>

                <div className="max-h-[60vh] overflow-y-auto divide-y divide-gray-50 dark:divide-base-200">
                    {shown.length === 0 && (
                        <div className="px-5 py-8 text-center text-xs text-gray-400">
                            没有可测试的模型，先点这一行的「刷新」拉取模型列表
                        </div>
                    )}
                    {shown.map(model => {
                        const r = results[model];
                        return (
                            <div key={model} className="flex items-center gap-3 px-5 py-2">
                                <code className="text-xs font-mono text-gray-800 dark:text-gray-200 w-56 shrink-0 truncate">{model}</code>
                                <div className="flex-1 min-w-0 text-[11px]">
                                    {r?.loading && <span className="text-gray-400">测试中…</span>}
                                    {r && !r.loading && r.success && (
                                        <span className="inline-flex items-center gap-1 text-emerald-600">
                                            <CheckCircle2 className="w-3.5 h-3.5" />
                                            成功{r.durationMs != null ? ` · ${(r.durationMs / 1000).toFixed(1)}s` : ''}
                                        </span>
                                    )}
                                    {r && !r.loading && !r.success && (
                                        <span className="inline-flex items-start gap-1 text-rose-600" title={r.message}>
                                            <XCircle className="w-3.5 h-3.5 shrink-0 mt-px" />
                                            <span className="truncate">
                                                {r.status ? `HTTP ${r.status} · ` : ''}{r.message || '失败'}
                                            </span>
                                        </span>
                                    )}
                                </div>
                                <button
                                    type="button"
                                    className="px-2 py-0.5 rounded-lg text-[11px] font-semibold bg-violet-50 text-violet-600 border border-violet-200/60 hover:bg-violet-100 disabled:opacity-50 dark:bg-violet-900/20 dark:text-violet-400 dark:border-violet-800/40"
                                    disabled={r?.loading || testingAll}
                                    onClick={() => testOne(model)}
                                >
                                    测试
                                </button>
                            </div>
                        );
                    })}
                </div>
            </div>
            <div className="modal-backdrop bg-black/40" onClick={onClose}></div>
        </div>,
        document.body,
    );
}
