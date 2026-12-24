/**
 * 设置页环境体检报告的展示模型（issue #152）。
 *
 * 体检走当前 endpoint：报告自带 environment（本地为 ''，WSL 为
 * 发行版名）与被查 core 的 home。界面必须把这两个标识摆在报告
 * 前面，切换环境后旧报告不得被误认成当前环境的结论；后端没给
 * 标识时明确写「未标注」，不默认冒充 Windows 本地。
 */
export interface DoctorReportView {
  environment: string | null;
  home: string;
  label: string;
  text: string;
}

/**
 * 体检报告所属环境的身份：环境名 + 环境代次（generation）。
 *
 * 只比环境名挡不住 A→B→A（Ubuntu→本地→Ubuntu，或同发行版重连）：
 * 切回来名字相同，迟到报告仍会被当成当前结论。后端每次环境切换
 * 递增 generation，前端 env 也带该字段，守卫与旧报告清除必须同时
 * 比代次。generation 缺失（env 未就绪或旧后端没给）记为 null：
 * 两边都缺失时退回只比环境名的旧行为（否则旧后端永远展示不了
 * 报告）；一边缺失一边有值说明环境来源已变，按已切换处理，
 * 宁可清掉也不误留。
 */
export interface DoctorEnvironmentIdentity {
  environment: string;
  generation: number | null;
}

export function doctorEnvironmentIdentity(
  env: { environment?: unknown; generation?: unknown } | null | undefined,
): DoctorEnvironmentIdentity {
  return {
    environment: typeof env?.environment === 'string' ? env.environment : '',
    generation:
      typeof env?.generation === 'number' && Number.isFinite(env.generation)
        ? env.generation
        : null,
  };
}

/** 报告的起始环境与当前环境是否仍是同一个（同名且同代次）。 */
export function sameDoctorEnvironment(
  start: DoctorEnvironmentIdentity,
  current: DoctorEnvironmentIdentity,
): boolean {
  return (
    start.environment === current.environment &&
    start.generation === current.generation
  );
}

export function doctorReportView(report: Record<string, unknown>): DoctorReportView {
  const environment = typeof report.environment === 'string' ? report.environment : null;
  const home = typeof report.home === 'string' ? report.home : '';
  const where =
    environment === null
      ? '环境未标注'
      : environment
        ? `WSL · ${environment}`
        : 'Windows 本地';
  return {
    environment,
    home,
    label: home ? `${where}（${home}）` : where,
    text: JSON.stringify(report, null, 2),
  };
}
