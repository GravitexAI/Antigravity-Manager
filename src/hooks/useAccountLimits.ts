// [GravitexAI] 账号级限流 / 权重共享缓存：列表每行都要显示权重
import { useEffect, useState } from 'react';
import { listAccountLimits, setAccountLimit, type AccountLimit } from '../services/accountOps';

let limits: Record<string, AccountLimit> = {};
let loaded = false;
const listeners = new Set<(l: Record<string, AccountLimit>) => void>();

function publish(next: Record<string, AccountLimit>) {
    limits = next;
    listeners.forEach(l => l(limits));
}

export async function reloadAccountLimits() {
    try {
        publish(await listAccountLimits());
        loaded = true;
    } catch {
        /* ignore */
    }
}

/** 只改传了的字段，其余保留 */
export async function updateAccountLimit(accountId: string, patch: Partial<AccountLimit>) {
    const current = limits[accountId];
    const next: AccountLimit = {
        concurrency: patch.concurrency ?? current?.concurrency ?? 0,
        rpm: patch.rpm ?? current?.rpm ?? 0,
        weight: patch.weight ?? current?.weight ?? 0,
    };
    await setAccountLimit(accountId, next);
    const copy = { ...limits };
    if (!next.concurrency && !next.rpm && !next.weight) delete copy[accountId];
    else copy[accountId] = next;
    publish(copy);
}

export function useAccountLimits(): Record<string, AccountLimit> {
    const [state, setState] = useState(limits);
    useEffect(() => {
        listeners.add(setState);
        if (!loaded) reloadAccountLimits();
        return () => {
            listeners.delete(setState);
        };
    }, []);
    return state;
}

export function weightOf(limits: Record<string, AccountLimit>, accountId: string): number {
    const w = limits[accountId]?.weight;
    return w && w > 0 ? w : 1;
}
