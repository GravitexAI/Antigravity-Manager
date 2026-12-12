// [GravitexAI] 测活记录共享状态：列表每行都要读，放模块级缓存，一分钟拉一次
import { useEffect, useState } from 'react';
import { getAccountHealth, runAccountHealthTest, type HealthConfig, type HealthRecord } from '../services/accountOps';

interface HealthSnapshot {
    config: HealthConfig | null;
    records: Record<string, HealthRecord>;
    testing: Set<string>;
    testingAll: boolean;
}

let snapshot: HealthSnapshot = { config: null, records: {}, testing: new Set(), testingAll: false };
const listeners = new Set<(s: HealthSnapshot) => void>();
let timer: ReturnType<typeof setInterval> | null = null;

function publish(next: Partial<HealthSnapshot>) {
    snapshot = { ...snapshot, ...next };
    listeners.forEach(l => l(snapshot));
}

export async function reloadAccountHealth() {
    try {
        const data = await getAccountHealth();
        publish({ config: data.config, records: data.records || {} });
    } catch {
        // 后端没起来时静默
    }
}

/** 测一批号（不传测全部）；结果合并进缓存 */
export async function testAccounts(ids?: string[]) {
    const all = !ids || ids.length === 0;
    publish(all ? { testingAll: true } : { testing: new Set([...snapshot.testing, ...ids!]) });
    try {
        const res = await runAccountHealthTest(ids);
        publish({ records: { ...snapshot.records, ...(res.records || {}) } });
    } finally {
        const testing = new Set(snapshot.testing);
        (ids || []).forEach(id => testing.delete(id));
        publish(all ? { testingAll: false } : { testing });
    }
}

export function useAccountHealth(): HealthSnapshot {
    const [state, setState] = useState(snapshot);
    useEffect(() => {
        listeners.add(setState);
        if (listeners.size === 1) {
            reloadAccountHealth();
            timer = setInterval(reloadAccountHealth, 60_000);
        }
        return () => {
            listeners.delete(setState);
            if (listeners.size === 0 && timer) {
                clearInterval(timer);
                timer = null;
            }
        };
    }, []);
    return state;
}

/** 停用原因分类，用于列表显示和筛选 */
export type DisableCategory = 'normal' | 'quota' | 'health' | 'banned' | 'forbidden' | 'manual';

export function disableCategory(account: {
    proxy_disabled?: boolean;
    proxy_disabled_reason?: string | null;
    disabled?: boolean;
    disabled_reason?: string | null;
    banned?: boolean;
    validation_blocked?: boolean;
}): DisableCategory {
    if (account.banned) return 'banned';
    const reason = `${account.proxy_disabled_reason || ''} ${account.disabled_reason || ''}`;
    if (!account.proxy_disabled && !account.disabled && !account.validation_blocked) return 'normal';
    if (reason.includes('企业周额度用完')) return 'quota';
    if (reason.includes('自动测活失败')) return 'health';
    if (account.validation_blocked || /403|forbidden|validation|location/i.test(reason)) return 'forbidden';
    if (/banned|tos_violation/i.test(reason)) return 'banned';
    return 'manual';
}

export const DISABLE_CATEGORY_LABELS: Record<DisableCategory, string> = {
    normal: '正常',
    quota: '额度用完',
    health: '测活失败',
    banned: '封禁',
    forbidden: '403 / 需验证',
    manual: '手动停用 / 其他',
};

export function timeAgo(unixSeconds: number): string {
    if (!unixSeconds) return '';
    const diff = Math.max(0, Date.now() / 1000 - unixSeconds);
    if (diff < 60) return '刚刚';
    if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
    if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
    return `${Math.floor(diff / 86400)} 天前`;
}
