/** Bridge oversize replies (#164): keep the channel alive, ask for a smaller page. */
export function isRecoverableOversizeError(message: string): boolean {
  return message.includes('核心消息过大') || message.includes('payload_too_large');
}

export function oversizeRecoveryMessage(operation: string): string {
  return `${operation} 返回超出单次传输上限，请缩小分页后重试，已提交的操作不会重复执行。`;
}
