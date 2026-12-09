// Pick::<0>  (consolidation.wire)
`timescale 1ns / 1ns
module Pick__K_0 (
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [7:0] a,
    /* verilator lint_on UNUSEDSIGNAL */
    output wire [3:0] y
);
    assign y = a[3:0];
endmodule
