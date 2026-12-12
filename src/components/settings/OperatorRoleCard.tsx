// [GravitexAI] 上号员管理：可建多个上号员，每人一个名字+密码，用自己的密码登录。
// 上号员只能上号、看账号与用量，不能改配置、看日志、导出凭证
import { useEffect, useState } from 'react';
import { request as invoke } from '../../utils/request';
import { showToast } from '../common/ToastContainer';

interface OperatorItem {
    id: string;
    name: string;
    enabled: boolean;
    created_at: number;
    last_seen_at?: number | null;
}

function fmtTime(ts?: number | null) {
    if (!ts) return '—';
    return new Date(ts * 1000).toLocaleString('zh-CN', { hour12: false });
}

export default function OperatorRoleCard() {
    const [list, setList] = useState<OperatorItem[] | null>(null);
    const [name, setName] = useState('');
    const [password, setPassword] = useState('');
    const [busy, setBusy] = useState(false);

    const load = () =>
        invoke<OperatorItem[]>('list_operators')
            .then(r => setList(r || []))
            .catch(() => setList([]));

    useEffect(() => {
        load();
    }, []);

    const run = async (fn: () => Promise<OperatorItem[]>, okMsg: string) => {
        setBusy(true);
        try {
            setList((await fn()) || []);
            showToast(okMsg, 'success');
            return true;
        } catch (err) {
            showToast(`${err}`, 'error');
            return false;
        } finally {
            setBusy(false);
        }
    };

    const create = async () => {
        const ok = await run(
            () => invoke<OperatorItem[]>('create_operator', { name: name.trim(), password: password.trim() }),
            `已添加上号员「${name.trim()}」`,
        );
        if (ok) {
            setName('');
            setPassword('');
        }
    };

    const input = 'px-2 py-1.5 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200 text-xs';
    const btn = 'px-2 py-1 rounded-md text-[11px] border disabled:opacity-50';

    return (
        <div className="bg-white dark:bg-base-100 rounded-xl p-5 border border-gray-100 dark:border-base-200 shadow-sm">
            <div className="text-sm font-bold text-gray-900 dark:text-gray-100">
                上号员
                <span className="ml-2 px-1.5 py-0.5 rounded text-[10px] bg-gray-100 dark:bg-base-200 text-gray-500">
                    {list === null ? '读取中' : `${list.filter(o => o.enabled).length} 个启用 / 共 ${list.length} 个`}
                </span>
            </div>
            <div className="mt-1 text-xs text-gray-500 leading-relaxed">
                每个上号员一个名字和密码，在登录页用「名字 + 密码」登录。只能看「账号管理」里自己上的号，可以批量授权上号、导入凭证、设项目、测试、看用量；
                不能改配置、看流量日志、导出凭证、删号、停用、改优先级。停用、删除或改密码后这个人立即下线。
            </div>

            <div className="mt-3 flex flex-wrap items-center gap-2">
                <input className={`${input} w-32`} placeholder="名字，如 张三" value={name} onChange={e => setName(e.target.value)} />
                <input
                    type="password"
                    autoComplete="new-password"
                    className={`${input} w-44`}
                    placeholder="密码，至少 8 位"
                    value={password}
                    onChange={e => setPassword(e.target.value)}
                />
                <button
                    type="button"
                    disabled={busy || !name.trim() || password.trim().length < 8}
                    className="px-3 py-1.5 rounded-lg text-xs font-semibold bg-blue-600 text-white hover:bg-blue-700 disabled:opacity-50"
                    onClick={create}
                >
                    添加上号员
                </button>
            </div>

            {list && list.length > 0 && (
                <table className="mt-3 w-full text-xs">
                    <thead>
                        <tr className="text-left text-gray-400 border-b border-gray-100 dark:border-base-200">
                            <th className="py-1.5 font-medium">名字</th>
                            <th className="py-1.5 font-medium">状态</th>
                            <th className="py-1.5 font-medium">创建时间</th>
                            <th className="py-1.5 font-medium" title="重启服务后清空">最近使用</th>
                            <th className="py-1.5 font-medium text-right">操作</th>
                        </tr>
                    </thead>
                    <tbody>
                        {list.map(o => (
                            <tr key={o.id} className="border-b border-gray-50 dark:border-base-200 text-gray-700 dark:text-gray-300">
                                <td className="py-1.5">{o.name}</td>
                                <td className="py-1.5">
                                    <span className={o.enabled ? 'text-emerald-600' : 'text-gray-400'}>{o.enabled ? '启用' : '已停用'}</span>
                                </td>
                                <td className="py-1.5">{fmtTime(o.created_at)}</td>
                                <td className="py-1.5">{fmtTime(o.last_seen_at)}</td>
                                <td className="py-1.5 text-right space-x-1">
                                    <button
                                        type="button"
                                        disabled={busy}
                                        className={`${btn} border-gray-200 text-gray-600 hover:bg-gray-50`}
                                        onClick={() => {
                                            const pwd = window.prompt(`给「${o.name}」设置新密码（至少 8 位）：`);
                                            if (pwd === null) return;
                                            run(() => invoke<OperatorItem[]>('update_operator', { id: o.id, password: pwd.trim() }), '密码已修改');
                                        }}
                                    >
                                        改密码
                                    </button>
                                    <button
                                        type="button"
                                        disabled={busy}
                                        className={`${btn} border-amber-200 text-amber-700 hover:bg-amber-50`}
                                        onClick={() => run(
                                            () => invoke<OperatorItem[]>('update_operator', { id: o.id, enabled: !o.enabled }),
                                            o.enabled ? `已停用「${o.name}」` : `已启用「${o.name}」`,
                                        )}
                                    >
                                        {o.enabled ? '停用' : '启用'}
                                    </button>
                                    <button
                                        type="button"
                                        disabled={busy}
                                        className={`${btn} border-rose-200 text-rose-600 hover:bg-rose-50`}
                                        onClick={() => {
                                            if (!window.confirm(`删除上号员「${o.name}」？删除后这个密码立即失效`)) return;
                                            run(() => invoke<OperatorItem[]>('delete_operator', { id: o.id }), `已删除「${o.name}」`);
                                        }}
                                    >
                                        删除
                                    </button>
                                </td>
                            </tr>
                        ))}
                    </tbody>
                </table>
            )}
        </div>
    );
}
