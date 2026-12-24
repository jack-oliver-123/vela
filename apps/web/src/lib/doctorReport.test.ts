import { describe, expect, it } from 'vitest';
import {
  doctorEnvironmentIdentity,
  doctorReportView,
  sameDoctorEnvironment,
} from './doctorReport';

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

describe('sameDoctorEnvironment (late-report guard / stale-report clearing)', () => {
  it('keeps the report when name and generation are unchanged', () => {
    const start = doctorEnvironmentIdentity({ environment: 'Ubuntu', generation: 3 });
    const current = doctorEnvironmentIdentity({ environment: 'Ubuntu', generation: 3 });
    expect(sameDoctorEnvironment(start, current)).toBe(true);
  });

  it('discards the report after A→B→A even though the name matches again', () => {
    // 体检在 Ubuntu（代次 1）开始，期间切到本地（代次 2）又切回
    // Ubuntu（代次 3）：名字相同但代次已变，迟到报告必须丢弃，
    // 已展示的旧报告也必须清除（守卫与清除共用此判断）。
    const start = doctorEnvironmentIdentity({ environment: 'Ubuntu', generation: 1 });
    const backToA = doctorEnvironmentIdentity({ environment: 'Ubuntu', generation: 3 });
    expect(sameDoctorEnvironment(start, backToA)).toBe(false);
  });

  it('discards the report after switching to another environment', () => {
    const start = doctorEnvironmentIdentity({ environment: 'Ubuntu', generation: 1 });
    const local = doctorEnvironmentIdentity({ environment: '', generation: 2 });
    expect(sameDoctorEnvironment(start, local)).toBe(false);
  });

  it('falls back to the name when neither side has a generation (old backend)', () => {
    const start = doctorEnvironmentIdentity({ environment: 'Ubuntu' });
    const current = doctorEnvironmentIdentity({ environment: 'Ubuntu' });
    expect(start.generation).toBeNull();
    expect(sameDoctorEnvironment(start, current)).toBe(true);
    const other = doctorEnvironmentIdentity({ environment: '' });
    expect(sameDoctorEnvironment(start, other)).toBe(false);
  });

  it('treats a generation appearing or disappearing as a switch', () => {
    const unknown = doctorEnvironmentIdentity({ environment: 'Ubuntu' });
    const known = doctorEnvironmentIdentity({ environment: 'Ubuntu', generation: 0 });
    expect(sameDoctorEnvironment(unknown, known)).toBe(false);
    expect(sameDoctorEnvironment(known, unknown)).toBe(false);
  });

  it('normalizes a missing env to an unnamed, generation-less identity', () => {
    expect(doctorEnvironmentIdentity(null)).toEqual({ environment: '', generation: null });
    expect(doctorEnvironmentIdentity(undefined)).toEqual({
      environment: '',
      generation: null,
    });
    expect(
      doctorEnvironmentIdentity({ environment: 'Ubuntu', generation: Number.NaN }),
    ).toEqual({ environment: 'Ubuntu', generation: null });
  });
});
