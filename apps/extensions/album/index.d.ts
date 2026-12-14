/** Photo operations are restricted to the system album app. */
export function listPhotos(directory: string): Promise<string[]>;
export function drawPhoto(directory: string, name: string, x: number, y: number, width: number, height: number): Promise<boolean>;
export function removePhoto(directory: string, name: string): Promise<boolean>;
