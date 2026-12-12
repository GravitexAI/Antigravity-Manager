import React, { useEffect, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { getEnterprisePoolUsage, setEnterprisePoolLimit, type EnterprisePoolUsage } from '../../services/accountService';

interface EnterprisePoolUsageProps {
    accountId: string;
    enabled: boolean;
    /** [GravitexAI] 企业项目 ID，用于手填周额度上限 */
    projectId?: string;
}

function formatReset(unixSeconds: number): string {
    if (!unixSeconds) return '';
    return new Date(unixSeconds * 1000).toLocaleString('zh-CN', {
        month: 'numeric',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
    });
}

function money(value: number): string {
    return value.toLocaleString('zh-CN', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

/** 企业项目共用的 Antigravity 周用量，显示在原有配额条下面。 */
export function EnterprisePoolUsageBar({ accountId, enabled, projectId }: EnterprisePoolUsageProps) {
    const [usage, setUsage] = useState<EnterprisePoolUsage | null>(null);
    const [error, setError] = useState('');
    const [reloadTick, setReloadTick] = useState(0);
    const [refreshing, setRefreshing] = useState(false);
    const [hint, setHint] = useState('');
    // 失败画面写在用量前面。换账号或重新打开时要先清掉，否则后面的成功结果出不来。
    const requestKey = `${accountId}:${enabled ? '1' : '0'}`;
    const [seenKey, setSeenKey] = useState(requestKey);
    if (requestKey !== seenKey) {
        setSeenKey(requestKey);
        setError('');
        setUsage(null);
    }

    useEffect(() => {
        if (!enabled) return;
        let cancelled = false;
        getEnterprisePoolUsage(accountId, reloadTick > 0)
            .then((data) => {
                if (cancelled) return;
                setError('');
                setUsage(data);
                // [GravitexAI] 手动刷新后本周还没有用量，提示先测一下
                setHint(reloadTick > 0 && data.used_usd === 0 && data.window_end === 0
                    ? '本周还没用过，Google 没有用量数据。先点「测试」调一次模型，1～2 分钟后再刷新'
                    : '');
            })
            .finally(() => {
                if (!cancelled) setRefreshing(false);
            })
            .catch((err: unknown) => {
                if (cancelled) return;
                const message = typeof err === 'string' ? err : (err as { message?: string })?.message;
                setError(message || '企业周用量读取失败');
            });
        return () => {
            cancelled = true;
        };
    }, [accountId, enabled, reloadTick]);

    const refresh = (e: React.MouseEvent) => {
        e.stopPropagation();
        setRefreshing(true);
        setReloadTick(t => t + 1);
    };

    // [GravitexAI] Google 监控的上限只在快用完时才更新，组织加席位后要手填（Plus 每席位 37.5 美元/周）
    const editLimit = async (e: React.MouseEvent) => {
        e.stopPropagation();
        if (!projectId) return;
        const current = usage && usage.limit_source === 'manual' ? String(usage.limit_usd) : '';
        const input = window.prompt(
            `项目 ${projectId} 的企业周额度上限（美元）\n控制台「使用情况与支出 → Antigravity 每周最多 X 美元」里的 X；留空则改回自动读取`,
            current,
        );
        if (input === null) return;
        const value = Number(input.trim());
        try {
            await setEnterprisePoolLimit(projectId, input.trim() && value > 0 ? value : null);
            setReloadTick(t => t + 1);
        } catch (err) {
            window.alert(`保存失败：${err}`);
        }
    };

    if (!enabled) return null;
    if (error) {
        return (
            <div className="mt-1 rounded-md border border-amber-200/80 bg-amber-50/70 px-2 py-1 text-[10px] text-amber-700 dark:border-amber-900/40 dark:bg-amber-950/30 dark:text-amber-300">
                企业周用量读取失败
                <button type="button" onClick={refresh} className="ml-2 underline">重试</button>
            </div>
        );
    }
    if (!usage) {
        return (
            <div className="mt-1 rounded-md border border-gray-100 bg-gray-50/60 px-2 py-1 text-[10px] text-gray-400 dark:border-base-200 dark:bg-white/5">
                正在读取企业周用量…
            </div>
        );
    }

    const usedPercent = usage.limit_usd > 0
        ? Math.min(100, Math.max(0, (usage.used_usd / usage.limit_usd) * 100))
        : 0;

    return (
        <div
            className="relative mt-1 overflow-hidden rounded-md border border-sky-200/80 bg-sky-50/50 px-2 py-1.5 dark:border-sky-900/50 dark:bg-sky-950/20"
            title="整个企业项目共用的 Antigravity 周额度，不是这个号个人的 5 小时配额"
        >
            <div className="pointer-events-none absolute inset-0">
                <div className="h-full bg-sky-500/15" style={{ width: `${usedPercent}%` }} />
            </div>
            <div className="relative flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[10px] leading-tight text-sky-900 dark:text-sky-100">
                <span className="font-semibold">企业周用量</span>
                {usage.limit_usd > 0 ? (
                    <>
                        <span className="font-mono font-semibold tabular-nums">
                            可用 {money(usage.remaining_usd)} / 总额 {money(usage.limit_usd)} 美元
                        </span>
                        <span className="font-mono tabular-nums">已用 {money(usage.used_usd)}（剩 {usage.remaining_percent}%）</span>
                    </>
                ) : (
                    <span className="font-mono tabular-nums">
                        已用 {money(usage.used_usd)} 美元 · 上限未设置
                    </span>
                )}
                {projectId && (
                    <button
                        type="button"
                        onClick={editLimit}
                        className="underline decoration-dotted text-sky-700 hover:text-sky-900 dark:text-sky-300"
                        title="Google 监控的上限不会随加席位更新，可在这里按控制台的数字手填"
                    >
                        {usage.limit_source === 'manual' ? '上限(手填)' : '设置上限'}
                    </button>
                )}
                {usage.used_usd === 0 && usage.window_end === 0 && (
                    <span className="text-sky-700/80 dark:text-sky-200/80">本周还没有用量</span>
                )}
                <button
                    type="button"
                    onClick={refresh}
                    disabled={refreshing}
                    className="inline-flex items-center gap-0.5 text-sky-700 hover:text-sky-900 disabled:opacity-50 dark:text-sky-300"
                    title="重新向 Google 读取（不走缓存），监控数据大约 1 分钟更新一次"
                >
                    <RefreshCw className={`h-2.5 w-2.5 ${refreshing ? 'animate-spin' : ''}`} />
                    刷新
                </button>
                {usage.window_end > 0 && (
                    <span className="text-sky-700/80 dark:text-sky-200/80">
                        {formatReset(usage.window_end)} 重置
                    </span>
                )}
            </div>
            {hint && (
                <div className="relative mt-1 text-[10px] text-amber-700 dark:text-amber-300">{hint}</div>
            )}
        </div>
    );
}
