// [GravitexAI] 当前登录角色：admin（管理员密码）或 operator（上号员密码）
import { useEffect, useState } from 'react';
import { request as invoke } from '../utils/request';

export type Role = 'admin' | 'operator';

let role: Role | null = null;
let operatorName = '';
let pending: Promise<void> | null = null;
const listeners = new Set<(r: Role | null) => void>();

function loadRole() {
    if (!pending) {
        pending = invoke<{ role: Role; name?: string }>('get_whoami')
            .then(res => {
                role = res?.role === 'operator' ? 'operator' : 'admin';
                operatorName = res?.name || '';
            })
            .catch(() => {
                // 老后端没有 whoami 接口时按管理员处理
                role = 'admin';
            })
            .finally(() => {
                listeners.forEach(l => l(role));
            });
    }
    return pending;
}

/** 返回 null 表示还在查询 */
export function useRole(): Role | null {
    const [state, setState] = useState<Role | null>(role);
    useEffect(() => {
        listeners.add(setState);
        if (role === null) loadRole();
        else setState(role);
        return () => {
            listeners.delete(setState);
        };
    }, []);
    return state;
}

export function useIsOperator(): boolean {
    return useRole() === 'operator';
}

/** 上号员名字（管理员为空） */
export function getOperatorName(): string {
    return operatorName;
}

/** 上号员能进的页面 */
export const OPERATOR_PATHS = ['/accounts', '/token-stats'];
