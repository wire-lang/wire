`timescale 1ns / 1ns
module GrayCount__W_3__S_Pix__D_Sys (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire [2:0] y
);
    reg [2:0] code;
    initial code = 3'd0;
    reg [2:0] first;
    initial first = 3'd0;
    reg [2:0] second;
    initial second = 3'd0;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t24 = {second[2:1], ^(second >> 0)};
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t31 = {_t24[2], {^(second >> 1), _t24[0]}};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [2:0] _t6;
    wire _t8;
    wire _t16 = _t8 | (x == _t6 + 3'd1) | (x == _t6 - 3'd1);
    always @(posedge clk) begin
        if (rst) begin
            first <= 3'd0;
            second <= 3'd0;
        end else begin
            first <= code;
            second <= first;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            code <= 3'd0;
        end else begin
            code <= x ^ x >> 1;
        end
    end
    past__N_1__T_u3__D_Pix \before (.pclk(pclk), .prst(prst), .x(x), .y(_t6));
    stable__T_u3__D_Pix _i1 (.pclk(pclk), .prst(prst), .x(x), .y(_t8));
`ifndef SYNTHESIS
    always @(posedge pclk) begin
        if (!(prst)) begin
            if (!_t16) $error("the count changes by more than one between edges");
        end
    end
`endif
    assign y = {^(second >> 2), _t31[1:0]};
endmodule
