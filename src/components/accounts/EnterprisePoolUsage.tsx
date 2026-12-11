import { useEffect, useState } from 'react';
import { getEnterprisePoolUsage, type EnterprisePoolUsage } from '../../services/accountService';

interface EnterprisePoolUsageProps {
    accountId: string;
    enabled: boolean;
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
export function EnterprisePoolUsageBar({ accountId, enabled }: EnterprisePoolUsageProps) {
    const [usage, setUsage] = useState<EnterprisePoolUsage | null>(null);
    const [error, setError] = useState('');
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
        getEnterprisePoolUsage(accountId)
            .then((data) => {
                if (cancelled) return;
                setError('');
                setUsage(data);
            })
            .catch((err: unknown) => {
                if (cancelled) return;
                const message = typeof err === 'string' ? err : (err as { message?: string })?.message;
                setError(message || '企业周用量读取失败');
            });
        return () => {
            cancelled = true;
        };
    }, [accountId, enabled]);

    if (!enabled) return null;
    if (error) {
        return (
            <div className="mt-1 rounded-md border border-amber-200/80 bg-amber-50/70 px-2 py-1 text-[10px] text-amber-700 dark:border-amber-900/40 dark:bg-amber-950/30 dark:text-amber-300">
                企业周用量读取失败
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
                <span className="font-mono tabular-nums">
                    已用 {money(usage.used_usd)} / {money(usage.limit_usd)} 美元
                </span>
                <span className="font-mono font-semibold tabular-nums">剩余 {usage.remaining_percent}%</span>
                {usage.window_end > 0 && (
                    <span className="text-sky-700/80 dark:text-sky-200/80">
                        {formatReset(usage.window_end)} 重置
                    </span>
                )}
            </div>
        </div>
    );
}
