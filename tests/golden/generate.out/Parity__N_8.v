// Parity::<8>  (generate.wire)
`timescale 1ns / 1ns
module Parity__N_8 (
    input wire [7:0] a,
    output wire odd
);
    assign odd = 1'b0 ^ a[0] ^ a[1] ^ a[2] ^ a[3] ^ a[4] ^ a[5] ^ a[6] ^ a[7];
endmodule
