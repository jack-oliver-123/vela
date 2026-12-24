import { describe, expect, it } from 'vitest';
import { doctorReportView } from './doctorReport';

describe('doctorReportView', () => {
  it('labels a WSL report with its distro and WSL home', () => {
    const view = doctorReportView({
      environment: 'Ubuntu',
      home: '/home/user/.vela',
      acp: { status: 'verified' },
    });
    expect(view.environment).toBe('Ubuntu');
    expect(view.label).toBe('WSL · Ubuntu（/home/user/.vela）');
    expect(view.text).toContain('"environment": "Ubuntu"');
  });

  it('labels a local report as Windows local with its home', () => {
    const view = doctorReportView({
      environment: '',
      home: 'C:\\Users\\user\\.vela',
      acp: { status: 'unconfigured' },
    });
    expect(view.label).toBe('Windows 本地（C:\\Users\\user\\.vela）');
  });

  it('does not pass an unlabelled report off as local', () => {
    const view = doctorReportView({ acp: { status: 'verified' } });
    expect(view.environment).toBeNull();
    expect(view.label).toBe('环境未标注');
  });
});
