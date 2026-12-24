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
