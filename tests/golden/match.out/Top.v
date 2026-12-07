`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire start,
    input wire [1:0] code,
    input wire [7:0] a,
    input wire [7:0] b,
    output wire busy,
    output wire [3:0] left,
    output wire [7:0] result,
    output wire [1:0] kind,
    output wire [1:0] op
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [5:0] state;
    initial state = 6'd0;
    wire [1:0] _t42 = state[5:4];
    wire _t44 = _t42 == 2'd1;
    wire [3:0] _t49 = state[3:0];
    wire [1:0] _t68 = code == 2'd0 ? 2'd0 : code == 2'd1 ? 2'd1 : code == 2'd2 ? 2'd2 : {2{1'bx}};
    wire [1:0] _t95 = (8'd1 <= a) & (a <= 8'hf) ? 2'd1 : (a & 8'h80) == 8'h80 ? 2'd3 : 2'd2;
    wire [5:0] _t39 = _t44 ? {2'd1, _t49 - 4'd1} : {2'd0, 4'd0};
    wire [5:0] _t40 = _t44 & (_t49 == 4'd0) ? {2'd2, 4'd0} : _t39;
    wire [5:0] _t41 = _t42 == 2'd0 ? (start ? {2'd1, 4'd3} : state) : _t40;
    always @(posedge clk) begin
        if (rst) begin
            state <= 6'd0;
        end else begin
            state <= _t41;
        end
    end
    assign busy = _t44 ? 1'b1 : 1'b0;
    assign left = _t44 ? _t49 : 4'd0;
    assign result = _t68 == 2'd0 ? a + b : _t68 == 2'd1 ? a - b : a << 1;
    assign kind = a == 8'd0 ? 2'd0 : _t95;
    assign op = _t68;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
