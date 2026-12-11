// Pass::<4>  (consolidation.wire)
`timescale 1ns / 1ns
module Pass (
    input wire [3:0] a,
    output wire [3:0] y
);
    assign y = a;
endmodule
