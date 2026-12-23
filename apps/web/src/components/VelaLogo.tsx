import { useState } from 'react';
import logoUrl from '../assets/vela-logo-512.png';
import { cn } from '../lib/utils';

export function VelaHeroLogo({ className }: { className?: string }) {
  const [failed, setFailed] = useState(false);
  return (
    <div
      aria-hidden="true"
      className={cn(
        'flex size-14 shrink-0 items-center justify-center overflow-hidden rounded-[15px] bg-[#1b1a18] shadow-[0_10px_26px_-10px_rgb(31_30_28/28%),0_2px_6px_rgb(31_30_28/12%)] dark:shadow-[0_12px_30px_-10px_rgb(0_0_0/58%),0_2px_8px_rgb(0_0_0/34%),inset_0_1px_0_rgb(255_255_255/12%)]',
        className,
      )}
    >
      {failed ? (
        <svg className="size-9" viewBox="0 0 48 48" fill="none">
          <path
            d="M9 31.5c-3-5.2.5-15.6 5.6-12.8 6.8 3.6 12.8 16.4 20 13.6 4.8-1.8 7.2-9.4 4.4-14.4-3-5.4-9.6-2-14.8 3.6C19.2 26.9 13 38.1 9 31.5Z"
            stroke="#F7F6F2"
            strokeWidth="4.2"
            strokeLinejoin="round"
          />
        </svg>
      ) : (
        <img
          src={logoUrl}
          alt=""
          className="size-full object-cover"
          draggable={false}
          onError={() => setFailed(true)}
        />
      )}
    </div>
  );
}

export function VelaMiniMark({ className }: { className?: string }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      fill="none"
      className={cn('size-[15px] shrink-0', className)}
    >
      <path
        d="M4.2 15.8c-1.5-2.6 0.2-7.8 2.8-6.4 3.4 1.8 6.4 8.2 10 6.8 2.4-.9 3.6-4.7 2.2-7.2-1.5-2.7-4.8-1-7.4 1.8-2.5 2.7-5.6 8.3-7.6 5Z"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinejoin="round"
      />
    </svg>
  );
}
