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
    localparam [1:0] State_Idle = 2'd0;
    localparam [1:0] State_Run = 2'd1;
    localparam [1:0] State_Done = 2'd2;
    localparam [1:0] Op_Add = 2'd0;
    localparam [1:0] Op_Sub = 2'd1;
    localparam [1:0] Op_Shl = 2'd2;
    reg [5:0] state;
    initial state = 6'd0;
    wire [1:0] state_tag = state[5:4];
    wire state_is_Run = state_tag == State_Run;
    wire [3:0] _t49 = state[3:0];
    reg [1:0] _t68;
    always @* begin
        case (code)
            Op_Add: _t68 = Op_Add;
            Op_Sub: _t68 = Op_Sub;
            Op_Shl: _t68 = Op_Shl;
            default: _t68 = {2{1'bx}};
        endcase
    end
    wire [1:0] _t95 = (8'd1 <= a) & (a <= 8'hf) ? 2'd1 : (a & 8'h80) == 8'h80 ? 2'd3 : 2'd2;
    wire [5:0] _t39 = state_is_Run ? {State_Run, _t49 - 4'd1} : {State_Idle, 4'd0};
    wire [5:0] _t40 = state_is_Run & (_t49 == 4'd0) ? {State_Done, 4'd0} : _t39;
    wire [5:0] _t41 = state_tag == State_Idle ? (start ? {State_Run, 4'd3} : state) : _t40;
    always @(posedge clk) begin
        if (rst) begin
            state <= 6'd0;
        end else begin
            state <= _t41;
        end
    end
    assign busy = state_is_Run ? 1'b1 : 1'b0;
    assign left = state_is_Run ? _t49 : 4'd0;
    assign result = _t68 == Op_Add ? a + b : _t68 == Op_Sub ? a - b : a << 1;
    assign kind = a == 8'd0 ? 2'd0 : _t95;
    assign op = _t68;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
