`timescale 1ns / 1ns
module Delta (
    input wire [7:0] a,
    input wire [7:0] b,
    output wire signed [8:0] diff,
    output wire a_bigger,
    output wire signed [8:0] clamped
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    wire [8:0] _t7 = {1'b0, a} - {1'b0, b};
    assign diff = $signed(_t7);
    assign a_bigger = $signed(9'd0) < $signed(_t7);
    assign clamped = $signed($signed(_t7) < $signed(9'h19c) ? 9'h19c : _t7);
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
