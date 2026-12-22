"""Send signed local transactions to compiled public examples in LiteSVM."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
from struct import Struct

from solders.account import Account
from solders.instruction import AccountMeta, Instruction
from solders.keypair import Keypair
from solders.litesvm import LiteSVM
from solders.pubkey import Pubkey
from solders.transaction import Transaction
from solders.transaction_metadata import FailedTransactionMetadata
from solders.transaction_status import InstructionErrorCustom, TransactionErrorInstructionError

WORDS = Struct("<QQ")
MAX = 2**64 - 1
PID = Pubkey(bytes([42]) * 32)


def check(elf, quota=False, fees=False):
    vm = LiteSVM().with_sigverify(True)
    payer = Keypair()
    funding = vm.airdrop(payer.pubkey(), 1_000_000_000)
    if isinstance(funding, FailedTransactionMetadata):
        raise RuntimeError(funding.err())
    vm.add_program(PID, elf)
    tested = {}

    def create(balance, deposits):
        key = Keypair()
        vm.set_account(key.pubkey(), Account(10_000_000, WORDS.pack(balance, deposits), PID, False, MAX))
        return key

    def send(name, account, calls, *, expected=None, fail=0, signer=True, writable=True):
        key = account.pubkey()
        before = vm.get_account(key)
        meta = AccountMeta(key, signer, writable)
        inputs = Struct("<4Q") if fees else WORDS
        instructions = [Instruction(PID, inputs.pack(*args), [meta]) for args in calls]
        # Repeated deposits use the same data with a new blockhash.
        vm.expire_blockhash()
        keys = [payer, account] if signer else [payer]
        tx = Transaction.new_signed_with_payer(instructions, payer.pubkey(), keys, vm.latest_blockhash())
        tx.verify()
        result = vm.send_transaction(tx)
        error = result.err() if isinstance(result, FailedTransactionMetadata) else None
        after = vm.get_account(key)
        if expected is None:
            rejection = TransactionErrorInstructionError(fail, InstructionErrorCustom(1))
            if error != rejection or after != before:
                raise RuntimeError(f"{name}: expected {rejection} and unchanged state, got {error}, {after}")
            tested[name] = f"Custom(1) at {fail}, unchanged account"
        else:
            wanted = Account(before.lamports, WORDS.pack(*expected), PID, False, before.rent_epoch)
            if error is not None or after != wanted:
                raise RuntimeError(f"{name}: expected {wanted}, got {error}, {after}")
            tested[name] = list(WORDS.unpack(after.data))

    if fees:
        account = create(0, 0)
        rate = MAX // 1_400_000
        cap = 2**40 - 1
        send("rounding edge", account, [(1_400_000, rate, MAX-2499, 1)],
             expected=(18_446_744_073_709, cap))
        send("wide product", account, [(1_000_000, MAX, MAX, 48972)], expected=(MAX, cap))
        send("fee overflow", account, [(1_400_000, MAX, 0, 1)])
        send("below cap", account, [(1, 1, cap-2501, 1)], expected=(1, cap-1))
        send("missing signer", account, [(1, 1, 0, 1)], signer=False)
        return tested

    if quota:
        relay = create(0, 0)
        send("first request", relay, [(0, 4)], expected=(1, 4))
        send("stale sequence", relay, [(0, 4)])
        send("missing signer", relay, [(1, 6)], signer=False)
        send("too many credits", relay, [(1, 11)])
        send("empty request", relay, [(1, 0)])
        send("next request", relay, [(1, 6)], expected=(2, 10))
        edge = create(7, 995)
        send("lifetime cap", edge, [(7, 6)])
        send("exact cap", edge, [(7, 5)], expected=(8, 1000))
        send("sequence overflow", create(MAX, 0), [(MAX, 1)])
        return tested

    wallet = create(60, 3)
    send("first deposit", wallet, [(25, 100)], expected=(85, 4))
    send("second deposit", wallet, [(5, 100)], expected=(90, 5))
    send("repeat deposit", wallet, [(5, 100)], expected=(95, 6))
    send("fee payer alone", wallet, [(5, 100)], signer=False)
    send("read only", wallet, [(5, 100)], writable=False)
    send("zero deposit", wallet, [(0, 100)])
    send("over limit", wallet, [(6, 100)])
    send("balance overflow", wallet, [(MAX, MAX)])
    send("transaction rollback", wallet, [(2, 100), (4, 100)], fail=1)
    send("exact limit after failures", wallet, [(5, 100)], expected=(100, 7))

    # The final count increment fails after the balance assignment. Check
    # the committed account itself, including its owner and lamports.
    edge = create(60, MAX - 1)
    send("last valid count", edge, [(1, 100)], expected=(61, MAX))
    send("late counter overflow", edge, [(1, 100)])
    return tested


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path, help="compiled example ELF")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--fees', action='store_true', help='run the fee bounds example instead')
    mode.add_argument('--quota', action='store_true', help='run the relay quota example instead')
    args = parser.parse_args()
    elf = args.elf.read_bytes()
    print(json.dumps(dict(elf_sha256=sha256(elf).hexdigest(), tests=check(elf, args.quota, args.fees)), indent=2))


if __name__ == "__main__":
    main()
