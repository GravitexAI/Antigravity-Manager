// [GravitexAI] 账号归属（谁上的号），只有管理员拉取；上号员返回空
import { useEffect, useState } from 'react';
import { request as invoke } from '../utils/request';

export interface AccountOwner {
    operator_id: string;
    operator_name: string;
    added_at: number;
}

let owners: Record<string, AccountOwner> = {};
let loaded = false;
const listeners = new Set<(o: Record<string, AccountOwner>) => void>();

export async function reloadAccountOwners() {
    try {
        owners = (await invoke<Record<string, AccountOwner>>('list_account_owners')) || {};
    } catch {
        owners = {};
    }
    loaded = true;
    listeners.forEach(l => l(owners));
}

export function useAccountOwners(enabled: boolean): Record<string, AccountOwner> {
    const [state, setState] = useState(owners);
    useEffect(() => {
        if (!enabled) return;
        listeners.add(setState);
        if (!loaded) reloadAccountOwners();
        return () => {
            listeners.delete(setState);
        };
    }, [enabled]);
    return enabled ? state : {};
}
