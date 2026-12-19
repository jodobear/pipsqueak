"""Small Unicode VT screen observer. Captured terminal bytes never reach stdout."""
import codecs
import re
import unicodedata
from dataclasses import dataclass


class Failure(RuntimeError):
    pass


def require(ok, message):
    if not ok:
        raise Failure(message)


@dataclass(frozen=True)
class Cell:
    text: str = ' '
    style: tuple = ()


class Screen:
    def __init__(self, rows=28, cols=120):
        self.rows, self.cols = rows, cols
        self.grid = self.blank()
        self.primary = None
        self.x = self.y = 0
        self.saved = (0, 0)
        self.style = {}
        self.pending = ''
        self.decoder = codecs.getincrementaldecoder('utf-8')('strict')
        self.modes = {7: True, 25: True, 47: False, 1047: False, 1049: False,
                      1000: False, 1002: False, 1003: False, 1004: False,
                      1006: False, 1015: False, 2004: False}
        self.top, self.bottom = 0, rows - 1
        self.mutations = 0
        self.resized = False
        self.drawn_after_resize = False

    def blank(self):
        return [[Cell() for _ in range(self.cols)] for _ in range(self.rows)]

    def resize(self, rows, cols):
        self.rows, self.cols = rows, cols
        # Invalidate cells. Never let pre-resize contents satisfy repaint acceptance.
        self.grid = self.blank()
        self.x = min(self.x, cols - 1)
        self.y = min(self.y, rows - 1)
        self.top, self.bottom = 0, rows - 1
        self.resized = True
        self.drawn_after_resize = False

    def row_text(self, row):
        return ''.join(' ' if dict(c.style).get('8') else c.text for c in row)

    def text(self):
        return '\n'.join(self.row_text(row) for row in self.grid)

    def token(self, text):
        matches = [y for y, row in enumerate(self.grid)
                   if text in self.row_text(row)]
        require(len(matches) == 1, 'note text absent or ambiguous on current screen')
        y = matches[0]
        row = tuple((c.text, c.style) for c in self.grid[y])
        return y, row

    def selection_witness(self, texts):
        rows = [self.token(text) for text in texts]
        # Cursor only counts when visible and on one of the note rows.
        cursor = next((i for i, (y, _) in enumerate(rows)
                       if self.modes[25] and self.y == y), None)
        return tuple(row for _, row in rows), cursor

    def scroll(self, n=1):
        for _ in range(min(n, self.bottom - self.top + 1)):
            self.grid.pop(self.top)
            self.grid.insert(self.bottom, [Cell() for _ in range(self.cols)])

    def linefeed(self):
        if self.y == self.bottom:
            self.scroll()
        else:
            self.y = min(self.rows - 1, self.y + 1)

    def put(self, char):
        category = unicodedata.category(char)
        require(category not in ('Cc', 'Cs'), 'raw content control character')
        require(not ('\u202a' <= char <= '\u202e' or '\u2066' <= char <= '\u2069'),
                'raw bidi formatting control')
        if unicodedata.combining(char) or char in ('\ufe0f', '\ufe0e', '\u200d'):
            x = min(self.x - 1, self.cols - 1)
            while x > 0 and self.grid[self.y][x].text == '': x -= 1
            if x >= 0:
                old = self.grid[self.y][x]
                self.grid[self.y][x] = Cell(old.text + char, old.style)
            return
        width = 2 if unicodedata.east_asian_width(char) in ('W', 'F') else 1
        if self.x >= self.cols or self.x + width > self.cols:
            if self.modes[7]:
                self.x = 0
                self.linefeed()
            else:
                self.x = self.cols - width
        style = tuple(sorted(self.style.items()))
        self.grid[self.y][self.x] = Cell(char, style)
        if width == 2: self.grid[self.y][self.x + 1] = Cell('', style)
        self.x += width
        self.mutations += 1
        self.drawn_after_resize = True

    def feed(self, data):
        self.pending += self.decoder.decode(data)
        while self.pending:
            c = self.pending[0]
            if c == '\x1b':
                if len(self.pending) < 2: return
                second = self.pending[1]
                if second in '78':
                    if second == '7': self.saved = (self.x, self.y)
                    else: self.x, self.y = self.saved
                    self.pending = self.pending[2:]
                    continue
                if second in '()':
                    if len(self.pending) < 3: return
                    require(self.pending[2] == 'B', 'unsupported character set')
                    self.pending = self.pending[3:]
                    continue
                require(second == '[', 'forbidden ESC/OSC/DCS/APC command')
                end = next((i for i in range(2, len(self.pending))
                            if '@' <= self.pending[i] <= '~'), None)
                if end is None:
                    require(len(self.pending) < 256, 'oversized CSI')
                    return
                self.csi(self.pending[2:end], self.pending[end])
                self.pending = self.pending[end + 1:]
                continue
            self.pending = self.pending[1:]
            if c == '\r': self.x = 0
            elif c == '\n': self.linefeed()
            elif c == '\b': self.x = max(0, self.x - 1)
            elif c == '\t': self.x = min(self.cols - 1, (self.x // 8 + 1) * 8)
            else: self.put(c)

    def sgr(self, nums):
        i = 0
        while i < len(nums):
            n = nums[i]
            if n == 0: self.style.clear()
            elif n in (1, 2, 3, 4, 5, 6, 7, 8, 9): self.style[str(n)] = True
            elif n in (22, 23, 24, 25, 27, 28, 29):
                for k in {22: ('1', '2'), 23: ('3',), 24: ('4',), 25: ('5', '6'),
                          27: ('7',), 28: ('8',), 29: ('9',)}[n]:
                    self.style.pop(k, None)
            elif 30 <= n <= 37 or 90 <= n <= 97: self.style['fg'] = n
            elif 40 <= n <= 47 or 100 <= n <= 107: self.style['bg'] = n
            elif n in (39, 49): self.style.pop('fg' if n == 39 else 'bg', None)
            elif n in (38, 48):
                require(i + 1 < len(nums) and nums[i + 1] in (2, 5), 'unsupported color')
                count = 4 if nums[i + 1] == 2 else 2
                require(i + count < len(nums), 'truncated color')
                self.style['fg' if n == 38 else 'bg'] = tuple(nums[i + 1:i + count + 1])
                i += count
            else: raise Failure('unsupported SGR')
            i += 1

    def csi(self, params, final):
        require(re.fullmatch(r'\??[0-9;]*', params) is not None, 'unsupported CSI parameters')
        if final in 'hl':
            require(params.startswith('?'), 'unsupported nonprivate mode')
            for item in params[1:].split(';'):
                mode = int(item or 0)
                require(mode in self.modes, 'forbidden terminal mode')
                value = final == 'h'
                if mode in (47, 1047, 1049) and self.modes[mode] != value:
                    if value:
                        self.primary = (self.grid, self.x, self.y)
                        self.grid = self.blank()
                        self.x = self.y = 0
                    elif self.primary:
                        self.grid, self.x, self.y = self.primary
                        self.primary = None
                self.modes[mode] = value
            return
        require(not params.startswith('?'), 'unsupported private CSI')
        nums = [int(v or 0) for v in params.split(';')]
        n = nums[0] or 1
        if final == 'm': self.sgr(nums)
        elif final in 'Hf':
            self.y = min(self.rows - 1, max(1, nums[0]) - 1)
            self.x = min(self.cols - 1, max(1, nums[1] if len(nums) > 1 else 1) - 1)
        elif final in 'ABCD':
            if final == 'A': self.y = max(0, self.y - n)
            if final == 'B': self.y = min(self.rows - 1, self.y + n)
            if final == 'C': self.x = min(self.cols - 1, self.x + n)
            if final == 'D': self.x = max(0, self.x - n)
        elif final == 'G': self.x = min(self.cols - 1, n - 1)
        elif final == 'd': self.y = min(self.rows - 1, n - 1)
        elif final in 'JK':
            require(nums[0] in (0, 1, 2, 3) and not (final == 'K' and nums[0] == 3), 'unsupported erase')
            if nums[0] == 3: return  # Erase scrollback does not change visible cells.
            for y in range(self.rows):
                for x in range(self.cols):
                    if final == 'K' and y != self.y: continue
                    before = x <= self.x if final == 'K' else (y, x) <= (self.y, self.x)
                    after = x >= self.x if final == 'K' else (y, x) >= (self.y, self.x)
                    if nums[0] == 2 or (nums[0] == 1 and before) or (nums[0] == 0 and after):
                        self.grid[y][x] = Cell(' ', tuple(sorted(self.style.items())))
        elif final == 's': self.saved = (self.x, self.y)
        elif final == 'u': self.x, self.y = self.saved
        elif final == 'r':
            top = (nums[0] or 1) - 1
            bottom = (nums[1] or self.rows) - 1 if len(nums) > 1 else self.rows - 1
            require(0 <= top <= bottom < self.rows, 'bad scroll region')
            self.top, self.bottom, self.x, self.y = top, bottom, 0, 0
        elif final == 'S': self.scroll(n)
        elif final == 'X':
            for x in range(self.x, min(self.cols, self.x + n)): self.grid[self.y][x] = Cell()
        else: raise Failure('unsupported CSI command')

    def finish(self):
        self.decoder.decode(b'', final=True)
        require(not self.pending, 'truncated escape sequence')
        require(self.modes[7] and self.modes[25] and
                not any(v for k, v in self.modes.items() if k not in (7, 25)),
                'terminal modes not restored')
